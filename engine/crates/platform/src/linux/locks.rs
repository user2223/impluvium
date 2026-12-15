// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    ffi::{OsStr, OsString},
    io,
};

use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, File, MetadataExt};
use rustix::{
    fs::{self, FlockOperation, Mode, OFlags},
    io::Errno,
    process::geteuid,
};

use super::{
    CONTROL_DIR, MountInfo, RealTree, errno, lock_namespace, metadata_if_present, object_id,
    open_child, open_directory_io, require_owned_dir,
};
use crate::{
    error::{Error, ErrorKind},
    tree::EntryName,
};

const LOCK_DIR: &str = "locks";
const LIBRARY_LOCK: &str = "library";
const LOCK_ATTEMPTS: usize = 3;

/// The requested advisory lock mode. Both modes return immediately on contention.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

/// The descriptor remains locked for the lifetime of this guard.
#[derive(Debug)]
#[must_use]
pub struct LockGuard {
    file: File,
    parent: Dir,
    name: OsString,
}

impl LockGuard {
    /// Verify that the name still refers to the locked object in its held directory.
    pub fn check_identity(&self) -> Result<(), Error> {
        if matches_name(&self.file, &self.parent, &self.name)? {
            return Ok(());
        }
        Err(Error::new(ErrorKind::IdentityChanged))
    }
}

impl RealTree {
    /// Acquire the per-game lock. The game identifier is used as a single name.
    pub fn try_game_lock(&self, game: &EntryName, mode: LockMode) -> Result<LockGuard, Error> {
        let mut name = game.as_os_str().to_os_string();
        name.push(".lock");
        self.try_lock(&name, mode)
    }

    /// Acquire the library-wide lock used for short metadata operations.
    pub fn try_library_lock(&self, mode: LockMode) -> Result<LockGuard, Error> {
        self.try_lock(OsStr::new(LIBRARY_LOCK), mode)
    }

    fn try_lock(&self, name: &OsStr, mode: LockMode) -> Result<LockGuard, Error> {
        self.mount.require_local()?;
        let root = &self.root.handle;
        require_owned_dir(root)?;
        let control = self.ensure_lock_directory(root, CONTROL_DIR)?;
        let locks = self.ensure_lock_directory(&control, LOCK_DIR)?;

        let operation = match mode {
            LockMode::Shared => FlockOperation::NonBlockingLockShared,
            LockMode::Exclusive => FlockOperation::NonBlockingLockExclusive,
        };
        let file = lock_current_entry(&locks, name, operation, |file| {
            file.sync_all()?;

            // Repeat the barriers after a failed initialization or if another
            // process created a directory before it could synchronize its parent.
            for directory in [&locks, &control, root.as_ref()] {
                fs::fsync(open_directory_io(directory)?).map_err(errno)?;
            }
            Ok(())
        })?;
        Ok(LockGuard {
            file,
            parent: locks,
            name: name.to_os_string(),
        })
    }

    fn ensure_lock_directory(&self, parent: &Dir, name: &str) -> Result<Dir, Error> {
        let open = || {
            fs::openat(
                parent,
                name,
                OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
        };
        let (fd, created) = match open() {
            Ok(fd) => (fd, false),
            Err(Errno::NOENT) => {
                let _guard = lock_namespace(parent)?;
                let mut builder = DirBuilder::new();
                builder.mode(0o700);
                let created = match parent.create_dir_with(name, &builder) {
                    Ok(()) => true,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                    Err(error) => return Err(error.into()),
                };
                (open().map_err(errno)?, created)
            }
            Err(error) => return Err(errno(error)),
        };
        let dir = Dir::from_std_file(fd.into());
        let mount = MountInfo::read(&dir)?;
        mount.require_local()?;
        if self.mount.differs_from(mount) {
            return Err(Error::new(ErrorKind::CrossDevice));
        }
        require_owned_dir(&dir)?;
        if created {
            return Ok(dir);
        }
        // A payload entry created under a different spelling must never be
        // adopted as a lock directory on a filesystem that aliases names.
        for entry in parent.entries()? {
            if entry?.file_name() == name {
                return Ok(dir);
            }
        }
        Err(Error::new(ErrorKind::AlreadyExists))
    }
}

fn lock_current_entry(
    parent: &Dir,
    name: &OsStr,
    operation: FlockOperation,
    mut confirm: impl FnMut(&File) -> Result<(), Error>,
) -> Result<File, Error> {
    for _ in 0..LOCK_ATTEMPTS {
        let file = open_lock_file(parent, name)?;
        fs::flock(&file, operation).map_err(errno)?;
        if !matches_name(&file, parent, name)? {
            continue;
        }
        confirm(&file)?;
        if matches_name(&file, parent, name)? {
            return Ok(file);
        }
    }
    Err(Error::new(ErrorKind::IdentityChanged))
}

fn open_lock_file(parent: &Dir, name: &OsStr) -> Result<File, Error> {
    let fd = match open_child(
        parent,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(fd) => fd,
        Err(error) => {
            // Some entry types cannot be opened for I/O at all.
            if metadata_if_present(parent, name)?.is_some_and(|entry| !entry.is_file()) {
                return Err(Error::new(ErrorKind::IdentityChanged));
            }
            return Err(error);
        }
    };
    let file = File::from_std(fd.into());
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(ErrorKind::IdentityChanged));
    }
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 || metadata.nlink() > 1
    {
        return Err(Error::new(ErrorKind::NotAvailable));
    }
    Ok(file)
}

fn matches_name(file: &File, parent: &Dir, name: &OsStr) -> Result<bool, Error> {
    let locked = object_id(&file.metadata()?);
    Ok(metadata_if_present(parent, name)?.is_some_and(|entry| object_id(&entry) == locked))
}

#[cfg(test)]
mod tests {
    use cap_std::ambient_authority;

    use super::{
        Dir, Error, ErrorKind, FlockOperation, LOCK_ATTEMPTS, OsStr, lock_current_entry,
        matches_name, open_lock_file,
    };
    use crate::linux::test_root::TestRoot;

    #[test]
    fn lock_acquisition_retries_replaced_entries_and_stops_after_the_limit() -> Result<(), Error> {
        let root = TestRoot::new()?;
        let dir = Dir::open_ambient_dir(&root.0, ambient_authority())?;
        let name = OsStr::new("game.lock");
        let operation = FlockOperation::NonBlockingLockExclusive;
        let replace = || -> Result<(), Error> {
            dir.remove_file(name)?;
            drop(open_lock_file(&dir, name)?);
            Ok(())
        };

        let mut attempts = 0;
        let current = lock_current_entry(&dir, name, operation, |_| {
            attempts += 1;
            if attempts == 1 {
                replace()?;
            }
            Ok(())
        })?;
        assert_eq!(attempts, 2);
        assert!(matches_name(&current, &dir, name)?);
        drop(current);

        let mut attempts = 0;
        let result = lock_current_entry(&dir, name, operation, |_| {
            attempts += 1;
            replace()
        });
        assert_eq!(attempts, LOCK_ATTEMPTS);
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(ErrorKind::IdentityChanged),
        );
        Ok(())
    }
}
