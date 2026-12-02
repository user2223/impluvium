// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The data directory of a running server.
//!
//! The directory must exist, belong to the user that runs the server and not be writable by its
//! group or by others. The server takes an exclusive advisory lock on `.impluvium-lock` inside it
//! and keeps it until the process ends. The database lock keeps two servers off one database; this
//! lock keeps two servers (with two different databases) off one data directory.
//!
//! The lock belongs to the open file, so the operating system drops it when the process dies, also
//! after a crash. Startup diagnostics deliberately name the configured data directory.

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;

/// The name of the lock file inside the data directory.
pub(crate) const LOCK_FILE: &str = ".impluvium-lock";
#[cfg(unix)]
const OPEN_LOCK_FILE: &str = "open the lock file";

/// Why the data directory cannot be used.
#[derive(Debug)]
pub(crate) enum DataDirError {
    /// The directory does not exist.
    Missing,
    /// The path is not a directory.
    NotADirectory,
    /// The directory belongs to another user than the one running the server.
    WrongOwner,
    /// The owner cannot create files or search the directory.
    NotWritable,
    /// The group or others may write to the directory.
    WritableByOthers,
    /// The lock file is not a plain file of this user (a link, a device, another owner).
    BadLockFile,
    /// Another process holds the lock.
    Locked,
    /// The checks are not implemented for this platform.
    #[cfg_attr(unix, allow(dead_code))]
    UnsupportedPlatform,
    /// An operating-system call failed.
    Io {
        operation: &'static str,
        source: io::Error,
    },
}

impl fmt::Display for DataDirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("the data directory does not exist"),
            Self::NotADirectory => f.write_str("the data directory path is not a directory"),
            Self::WrongOwner => {
                f.write_str("the data directory is not owned by the user running the server")
            }
            Self::NotWritable => {
                f.write_str("the data directory is not writable and searchable by its owner")
            }
            Self::WritableByOthers => f.write_str(
                "the data directory can be written by its group or by other users; \
                 remove those permissions (for example with chmod go-w)",
            ),
            Self::BadLockFile => f.write_str(
                "the lock file in the data directory is not a plain file of the user running the server",
            ),
            Self::Locked => f.write_str("another server uses this data directory"),
            Self::UnsupportedPlatform => {
                f.write_str("the data directory checks are only supported on Unix platforms")
            }
            Self::Io { operation, source } => {
                write!(f, "data directory: {operation} failed: {source}")
            }
        }
    }
}

impl std::error::Error for DataDirError {}

impl DataDirError {
    /// The cause, effective process identity and an operator remedy, without a path.
    pub(crate) fn guidance(&self) -> String {
        #[cfg(unix)]
        {
            // SAFETY: these calls have no preconditions and cannot fail.
            let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
            let identity = format!("effective UID {user}, GID {group}");
            match self {
                Self::WrongOwner | Self::NotWritable | Self::WritableByOthers | Self::Io { .. } => {
                    let mut guidance = format!(
                        "{self}; {identity}; set ownership of the directory and its contents to \
                         {user}:{group} and owner permissions to 0700; ensure the DATA mount is \
                         writable for this identity, including user namespace mappings. \
                         The server does not change ownership"
                    );
                    if matches!(
                        self,
                        Self::Io { operation, source }
                            if *operation == OPEN_LOCK_FILE
                                && source.kind() == io::ErrorKind::PermissionDenied
                    ) {
                        guidance.push_str(
                            ". Check that .impluvium-lock itself allows owner read and write \
                             access (for example with chmod 0600)",
                        );
                    }
                    guidance
                }
                Self::Missing => format!(
                    "{self}; {identity}; create or mount the DATA directory with ownership \
                     {user}:{group}, mode 0700 and a writable mount"
                ),
                _ => format!("{self}; {identity}"),
            }
        }
        #[cfg(not(unix))]
        self.to_string()
    }

    pub(crate) fn diagnostic(&self, path: &Path) -> String {
        format!("IMPLUVIUM_DATA_DIR {path:?}: {}", self.guidance())
    }
}

/// A checked data directory whose lock this process holds. Dropping it releases the lock.
#[derive(Debug)]
pub(crate) struct DataDirectory {
    _lock: File,
}

#[cfg(unix)]
fn io_error(operation: &'static str) -> impl FnOnce(io::Error) -> DataDirError {
    move |source| DataDirError::Io { operation, source }
}

/// Checks the directory and takes the exclusive lock.
#[cfg(unix)]
pub(crate) fn open(path: &Path) -> Result<DataDirectory, DataDirError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    // SAFETY: geteuid takes no arguments, has no preconditions and cannot fail.
    let user = unsafe { libc::geteuid() };
    // The path itself may be a link that the operator set up; its target is what is checked.
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(DataDirError::Missing);
        }
        Err(error) => return Err(io_error("inspect")(error)),
    };
    if !meta.is_dir() {
        return Err(DataDirError::NotADirectory);
    }
    check_directory(meta.uid(), meta.mode(), user)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join(LOCK_FILE))
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => DataDirError::BadLockFile,
            _ => io_error(OPEN_LOCK_FILE)(error),
        })?;
    let lock_meta = file.metadata().map_err(io_error("inspect the lock file"))?;
    if !lock_meta.is_file() || lock_meta.uid() != user {
        return Err(DataDirError::BadLockFile);
    }
    match file.try_lock() {
        Ok(()) => {
            check_writable(path, File::open("/dev/urandom").ok())?;
            Ok(DataDirectory { _lock: file })
        }
        Err(TryLockError::WouldBlock) => Err(DataDirError::Locked),
        Err(TryLockError::Error(source)) => Err(DataDirError::Io {
            operation: "lock",
            source,
        }),
    }
}

/// Test actual file creation as well as mode bits: ACLs and read-only mounts also matter.
/// The directory lock serialises these checks; unique names tolerate a previous crash.
#[cfg(unix)]
fn check_writable(path: &Path, mut random: Option<impl Read>) -> Result<(), DataDirError> {
    use std::os::unix::fs::OpenOptionsExt;

    for _ in 0..16 {
        let mut bytes = [0; 16];
        let suffix = if random
            .as_mut()
            .is_some_and(|source| source.read_exact(&mut bytes).is_ok())
        {
            format!("{:032x}", u128::from_ne_bytes(bytes))
        } else {
            fallback_suffix()
        };
        let probe = path.join(format!(".impluvium-write-check-{suffix}"));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&probe)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error("create a file in the directory")(error)),
        };
        // Remove the directory entry before writing so a crash during the write leaves no file.
        std::fs::remove_file(&probe).map_err(io_error("remove a file from the directory"))?;
        return file
            .write_all(b"write check\n")
            .map_err(io_error("write a file in the directory"));
    }
    Err(DataDirError::Io {
        operation: "create a unique write-check file",
        source: io::ErrorKind::AlreadyExists.into(),
    })
}

/// The probe needs a fresh name, with exclusive creation protecting against collisions.
#[cfg(unix)]
fn fallback_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{pid:x}-{count:x}")
}

/// Not supported off Unix: the server runs on Linux.
#[cfg(not(unix))]
pub(crate) fn open(_path: &Path) -> Result<DataDirectory, DataDirError> {
    Err(DataDirError::UnsupportedPlatform)
}

/// Owner and write permissions of the directory itself.
#[cfg(unix)]
fn check_directory(owner: u32, mode: u32, user: u32) -> Result<(), DataDirError> {
    if owner != user {
        return Err(DataDirError::WrongOwner);
    }
    if mode & 0o022 != 0 {
        return Err(DataDirError::WritableByOthers);
    }
    if mode & 0o300 != 0o300 {
        return Err(DataDirError::NotWritable);
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn a_second_lock_is_refused_until_the_first_is_dropped() {
        let scratch = Scratch::new("lock");
        let first = open(scratch.path()).expect("the first lock");
        let error = open(scratch.path()).unwrap_err();
        assert!(matches!(error, DataDirError::Locked), "{error}");
        assert_eq!(error.to_string(), "another server uses this data directory");
        drop(first);
        open(scratch.path()).expect("the lock is free again");
    }

    #[test]
    fn owner_and_write_permissions_of_the_directory_are_checked() {
        assert!(check_directory(1000, 0o40755, 1000).is_ok());
        assert!(check_directory(1000, 0o40700, 1000).is_ok());
        assert!(matches!(
            check_directory(0, 0o40755, 1000),
            Err(DataDirError::WrongOwner)
        ));
        for mode in [0o40775, 0o40757, 0o40777] {
            assert!(
                matches!(
                    check_directory(1000, mode, 1000),
                    Err(DataDirError::WritableByOthers)
                ),
                "{mode:o}"
            );
        }
        let scratch = Scratch::new("mode");
        std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(matches!(
            open(scratch.path()),
            Err(DataDirError::WritableByOthers)
        ));
    }

    #[test]
    fn a_missing_directory_a_file_and_a_linked_lock_file_are_refused() {
        let scratch = Scratch::new("kinds");
        let missing = scratch.path().join("absent");
        assert!(matches!(open(&missing), Err(DataDirError::Missing)));
        let file = scratch.path().join("plain");
        std::fs::write(&file, b"x").unwrap();
        assert!(matches!(open(&file), Err(DataDirError::NotADirectory)));
        let data = scratch.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&file, data.join(LOCK_FILE)).unwrap();
        assert!(matches!(open(&data), Err(DataDirError::BadLockFile)));
    }

    #[test]
    fn an_unwritable_directory_is_refused_even_with_an_existing_lock_file() {
        let scratch = Scratch::new("not-writable");
        drop(open(scratch.path()).unwrap());
        for mode in [0o500, 0o600] {
            let permissions = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(scratch.path(), permissions).unwrap();
            assert!(matches!(
                open(scratch.path()),
                Err(DataDirError::NotWritable)
            ));
            assert_eq!(
                std::fs::metadata(scratch.path()).unwrap().mode() & 0o777,
                mode
            );
        }
        std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn ownership_and_write_failures_name_the_directory_identity_and_fix() {
        let path = Path::new("/srv/impluvium/data\nline");
        let wrong_owner = check_directory(10002, 0o40700, 10001).unwrap_err();
        for error in [
            wrong_owner,
            DataDirError::NotWritable,
            DataDirError::Io {
                operation: OPEN_LOCK_FILE,
                source: io::ErrorKind::PermissionDenied.into(),
            },
            DataDirError::Io {
                operation: "create a file in the directory",
                source: io::Error::from_raw_os_error(libc::EROFS),
            },
        ] {
            let message = error.diagnostic(path);
            // SAFETY: these calls have no preconditions and cannot fail.
            let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
            assert!(message.contains(&format!("{path:?}")), "{message}");
            assert!(
                message.contains(&format!("effective UID {user}, GID {group}")),
                "{message}"
            );
            assert!(
                message.contains(&format!(
                    "ownership of the directory and its contents to {user}:{group}"
                )),
                "{message}"
            );
            assert!(message.contains("DATA mount"), "{message}");
            assert!(message.contains("does not change ownership"), "{message}");
            assert_eq!(message.lines().count(), 1);
        }
    }

    #[test]
    fn checking_writability_leaves_only_the_lock_file() {
        let scratch = Scratch::new("write-check");
        let _directory = open(scratch.path()).unwrap();
        let names: Vec<_> = std::fs::read_dir(scratch.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from(LOCK_FILE)]);
    }

    #[test]
    fn checking_writability_works_without_random_bytes() {
        let scratch = Scratch::new("write-check-fallback");
        for random in [None, Some(io::empty())] {
            check_writable(scratch.path(), random).expect("writable DATA needs no random source");
        }
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
    }

    #[test]
    fn stale_probes_from_a_reused_pid_do_not_block_startup() {
        let scratch = Scratch::new("stale-probe");
        let pid = std::process::id();
        for n in 0..128 {
            let path = scratch
                .path()
                .join(format!(".impluvium-write-check-{pid}-{n}"));
            std::fs::write(path, b"stale").unwrap();
        }
        let _directory =
            open(scratch.path()).expect("stale probes cannot block a writable directory");
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 129);
        for n in 0..128 {
            let path = scratch
                .path()
                .join(format!(".impluvium-write-check-{pid}-{n}"));
            assert_eq!(std::fs::read(path).unwrap().as_slice(), b"stale");
        }
    }

    #[test]
    fn a_denied_lock_file_open_explains_how_to_fix_the_file() {
        // Use the OS error directly so this test also runs as a privileged user.
        let error = io_error(OPEN_LOCK_FILE)(io::ErrorKind::PermissionDenied.into());
        let message = error.guidance();
        assert!(message.contains(".impluvium-lock itself"), "{message}");
        assert!(message.contains("chmod 0600"), "{message}");
        assert!(message.contains("DATA mount"), "{message}");
    }
}
