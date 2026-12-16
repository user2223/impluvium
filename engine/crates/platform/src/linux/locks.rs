// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::ffi::{OsStr, OsString};

use cap_std::fs::{Dir, File, MetadataExt};
use rustix::{
    fd::AsFd,
    fs::{self, FlockOperation, Mode, OFlags},
    process::{Pid, geteuid, getpid},
};

use super::{
    CONTROL_DIR, LOCK_DIR, RealTree, errno, metadata_if_present, object_id, open_child,
    open_directory_io, require_owned_dir,
};
use crate::{
    error::{Error, ErrorKind},
    tree::EntryName,
};

const LIBRARY_LOCK: &str = "library";
const LOCK_ATTEMPTS: usize = 3;

/// An advisory lock owned by the acquiring process.
#[derive(Debug)]
pub(super) struct Flock<T: AsFd> {
    file: T,
    owner: Pid,
}

impl<T: AsFd> Flock<T> {
    pub(super) fn acquire(file: T, operation: FlockOperation) -> Result<Self, Error> {
        fs::flock(&file, operation).map_err(errno)?;
        Ok(Self {
            file,
            owner: getpid(),
        })
    }
}

impl<T: AsFd> Drop for Flock<T> {
    fn drop(&mut self) {
        // A fork can retain this open file description until exec, even
        // with close-on-exec. Leave unlocking to the acquiring process.
        if getpid() == self.owner {
            let _ = fs::flock(&self.file, FlockOperation::Unlock);
        }
    }
}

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
    lock: Flock<File>,
    parent: Dir,
    name: OsString,
}

impl LockGuard {
    /// Verify that the name still refers to the locked object in its held directory.
    pub fn check_identity(&self) -> Result<(), Error> {
        if matches_name(&self.lock.file, &self.parent, &self.name)? {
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
        let control = self.ensure_private_directory(root, CONTROL_DIR)?;
        let locks = self.ensure_private_directory(&control, LOCK_DIR)?;

        let operation = match mode {
            LockMode::Shared => FlockOperation::NonBlockingLockShared,
            LockMode::Exclusive => FlockOperation::NonBlockingLockExclusive,
        };
        let lock = lock_current_entry(&locks, name, operation, |file| {
            file.sync_all()?;

            // Repeat the barriers after a failed initialization or if another
            // process created a directory before it could synchronize its parent.
            for directory in [&locks, &control, root.as_ref()] {
                fs::fsync(open_directory_io(directory)?).map_err(errno)?;
            }
            Ok(())
        })?;
        Ok(LockGuard {
            lock,
            parent: locks,
            name: name.to_os_string(),
        })
    }
}

fn lock_current_entry(
    parent: &Dir,
    name: &OsStr,
    operation: FlockOperation,
    mut confirm: impl FnMut(&File) -> Result<(), Error>,
) -> Result<Flock<File>, Error> {
    for _ in 0..LOCK_ATTEMPTS {
        let lock = Flock::acquire(open_lock_file(parent, name)?, operation)?;
        if !matches_name(&lock.file, parent, name)? {
            continue;
        }
        confirm(&lock.file)?;
        if matches_name(&lock.file, parent, name)? {
            return Ok(lock);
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
    use std::{fs, os::unix::fs::PermissionsExt};

    use cap_std::ambient_authority;

    use super::{
        AsFd, Dir, Error, ErrorKind, FlockOperation, LOCK_ATTEMPTS, LockMode, OsStr, RealTree,
        lock_current_entry, matches_name, open_lock_file,
    };
    use crate::linux::{lock_namespace, test_root::TestRoot};

    #[test]
    fn library_lock_drop_unlocks_a_shared_open_file_description() -> Result<(), Error> {
        let root = TestRoot::new()?;
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700))?;
        let tree = RealTree::open(&root.0)?;
        for mode in [LockMode::Shared, LockMode::Exclusive] {
            let guard = tree.try_library_lock(mode)?;
            // A duplicate models the descriptor retained by a child before exec.
            let inherited = guard.lock.file.as_fd().try_clone_to_owned()?;
            assert_eq!(
                tree.try_library_lock(LockMode::Exclusive)
                    .err()
                    .map(|error| error.kind()),
                Some(ErrorKind::Busy),
            );
            drop(guard);
            let next = tree.try_library_lock(LockMode::Exclusive)?;
            next.check_identity()?;
            drop(inherited);
        }
        Ok(())
    }

    #[test]
    fn namespace_lock_drop_unlocks_a_shared_open_file_description() -> Result<(), Error> {
        let root = TestRoot::new()?;
        let dir = Dir::open_ambient_dir(&root.0, ambient_authority())?;
        let guard = lock_namespace(&dir)?;
        let inherited = guard.file.as_fd().try_clone_to_owned()?;
        assert_eq!(
            lock_namespace(&dir).err().map(|error| error.kind()),
            Some(ErrorKind::Busy),
        );
        drop(guard);
        let _next = lock_namespace(&dir)?;
        drop(inherited);
        Ok(())
    }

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
        assert!(matches_name(&current.file, &dir, name)?);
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
