// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Exclusive access to a local run record and its live process binding.

use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use rustix::{
    fs::{self, AtFlags, FlockOperation, Mode, OFlags, RenameFlags},
    io::Errno,
    process::{Pid, Signal, getpid},
};

use crate::{
    error::{Error, ErrorKind},
    linux::{
        process::{BootId, ProcessHandle, ProcessStamp, os_error, parse_pid, stale},
        require_local_filesystem,
    },
};

const LOCK_NAME: &str = "run.lock";
const RECORD_NAME: &str = "run.record";
const MAX_RECORD_LEN: usize = 256;
const FILE_FLAGS: OFlags = OFlags::CLOEXEC
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
static PENDING_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileId {
    device: u64,
    inode: u64,
}

impl FileId {
    fn read(file: &File) -> Result<Self, Error> {
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(stale());
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn at(directory: &File, name: &str) -> Result<Self, Error> {
        let opened = fs::openat(
            directory,
            name,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(binding_error)?;
        Self::read(&File::from(opened))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct RunRecord {
    process: ProcessStamp,
    lock: FileId,
    start_state: RunStartState,
}

/// What the durable run record can establish about start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunStartState {
    /// The recorded start barrier. Treat the run as possibly started.
    MayHaveStarted,
}

impl RunRecord {
    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split_ascii_whitespace();
        if fields.next()? != "2" || fields.next()? != "may_have_started" {
            return None;
        }
        let process = ProcessStamp {
            boot: BootId::parse(fields.next()?)?,
            pid: parse_pid(fields.next()?)?,
            start_time: fields.next()?.parse().ok()?,
        };
        let lock = FileId {
            device: fields.next()?.parse().ok()?,
            inode: fields.next()?.parse().ok()?,
        };
        fields.next().is_none().then_some(Self {
            process,
            lock,
            start_state: RunStartState::MayHaveStarted,
        })
    }
}

/// Hold the flock throughout record access and any signalling. Use a private
/// directory on a local file system and keep the lock entry after release.
pub struct RunGuard {
    directory: File,
    #[allow(
        dead_code,
        reason = "Held so that dropping the guard releases the lock"
    )]
    lock: RunLock,
    id: FileId,
    boot: BootId,
    binding: Option<ProcessHandle>,
}

struct RunLock {
    file: File,
    owner: Pid,
}

impl Drop for RunLock {
    fn drop(&mut self) {
        if getpid() == self.owner {
            let _ = fs::flock(&self.file, FlockOperation::Unlock);
        }
    }
}

impl RunGuard {
    pub fn acquire(directory: &Path) -> Result<Self, Error> {
        Self::acquire_with(directory, |directory| {
            let stats = fs::fstatfs(directory).map_err(os_error)?;
            Ok(stats.f_type as u32)
        })
    }

    fn acquire_with(
        directory: &Path,
        filesystem_type: impl FnOnce(&File) -> Result<u32, Error>,
    ) -> Result<Self, Error> {
        let directory = File::from(
            fs::open(
                directory,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(os_error)?,
        );
        require_local_filesystem(filesystem_type(&directory)?)?;
        let lock = fs::openat(
            &directory,
            LOCK_NAME,
            OFlags::RDWR | OFlags::CREATE | FILE_FLAGS,
            PRIVATE_FILE,
        )
        .map_err(|error| {
            // Some non-regular entries cannot be opened for I/O.
            if let Err(identity) = FileId::at(&directory, LOCK_NAME)
                && identity.kind() == ErrorKind::IdentityChanged
            {
                return identity;
            }
            binding_error(error)
        })?;
        let lock = File::from(lock);
        let id = FileId::read(&lock)?;
        loop {
            match fs::flock(&lock, FlockOperation::NonBlockingLockExclusive) {
                Err(Errno::INTR) => continue,
                result => result.map_err(os_error)?,
            }
            break;
        }
        let lock = RunLock {
            file: lock,
            owner: getpid(),
        };
        let guard = Self {
            directory,
            lock,
            id,
            boot: BootId::read()?,
            binding: None,
        };
        guard.check_lock()?;
        Ok(guard)
    }

    pub(crate) fn read_record(&self) -> Result<RunRecord, Error> {
        self.check_lock()?;
        let record = File::from(
            fs::openat(
                &self.directory,
                RECORD_NAME,
                OFlags::RDONLY | FILE_FLAGS,
                Mode::empty(),
            )
            .map_err(binding_error)?,
        );
        if !record.metadata()?.is_file() {
            return Err(stale());
        }
        let mut bytes = Vec::new();
        record
            .take(MAX_RECORD_LEN as u64 + 1)
            .read_to_end(&mut bytes)?;
        let parsed = std::str::from_utf8(&bytes)
            .ok()
            .filter(|text| text.len() <= MAX_RECORD_LEN)
            .and_then(RunRecord::parse)
            .ok_or_else(stale)?;
        self.check_lock()?;
        if parsed.lock != self.id || parsed.process.boot != self.boot {
            return Err(stale());
        }
        Ok(parsed)
    }

    pub fn start_state(&self) -> Result<RunStartState, Error> {
        Ok(self.read_record()?.start_state)
    }

    /// Publish the initial record and retain its exact pidfd under this lock.
    /// Existing records require a separate recovery decision.
    #[cfg(test)]
    pub(crate) fn write_record(&mut self, process: &ProcessHandle) -> Result<(), Error> {
        self.write_record_with(process, || Ok(()))
    }

    pub(crate) fn write_record_with(
        &mut self,
        process: &ProcessHandle,
        after_write: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        match self.read_record() {
            Ok(_) => return Err(Error::new(ErrorKind::AlreadyExists)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if self.binding.is_some() || process.stamp().boot != self.boot {
            return Err(stale());
        }
        self.check_lock()?;
        let sequence = PENDING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let pending = format!("run.record.pending.{}.{sequence}", getpid());
        let mut file = File::from(
            fs::openat(
                &self.directory,
                pending.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | FILE_FLAGS,
                PRIVATE_FILE,
            )
            .map_err(os_error)?,
        );
        let id = FileId::read(&file)?;
        let publication =
            self.publish_record(&mut file, &pending, id, process.stamp(), after_write);
        if let Err(error) = publication {
            self.remove_pending(&pending, id);
            return Err(error);
        }
        self.binding = Some(process.clone());
        Ok(())
    }

    pub(crate) fn signal(&self, signal: Signal) -> Result<(), Error> {
        let record = self.read_record().map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                stale()
            } else {
                error
            }
        })?;
        let bound = self.binding.as_ref().ok_or_else(stale)?;
        if &record.process != bound.stamp() {
            return Err(stale());
        }
        self.check_lock()?;
        bound.signal(signal)
    }

    fn check_lock(&self) -> Result<(), Error> {
        self.check_entry(LOCK_NAME, self.id)
    }

    fn check_entry(&self, name: &str, id: FileId) -> Result<(), Error> {
        match FileId::at(&self.directory, name) {
            Ok(current) if current == id => Ok(()),
            Ok(_) => Err(stale()),
            Err(error) if error.kind() == ErrorKind::NotFound => Err(stale()),
            Err(error) => Err(error),
        }
    }

    fn remove_pending(&self, pending: &str, id: FileId) {
        if self.check_lock().is_ok() && self.check_entry(pending, id).is_ok() {
            let _ = fs::unlinkat(&self.directory, pending, AtFlags::empty());
        }
    }

    fn publish_record(
        &self,
        file: &mut File,
        pending: &str,
        id: FileId,
        stamp: &ProcessStamp,
        after_write: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        writeln!(
            file,
            "2 may_have_started {} {} {} {} {}",
            stamp.boot.as_str(),
            stamp.pid,
            stamp.start_time,
            self.id.device,
            self.id.inode
        )?;
        after_write()?;
        file.sync_all()?;
        self.check_lock()?;
        self.check_entry(pending, id)?;
        fs::renameat_with(
            &self.directory,
            pending,
            &self.directory,
            RECORD_NAME,
            RenameFlags::NOREPLACE,
        )
        .map_err(os_error)?;
        self.directory.sync_all()?;
        self.check_entry(RECORD_NAME, id)?;
        self.check_lock()
    }
}

fn binding_error(error: Errno) -> Error {
    match error {
        Errno::LOOP => stale(),
        _ => os_error(error),
    }
}

#[cfg(test)]
mod tests {
    use std::fs as std_fs;

    use super::*;
    use crate::linux::process::TestDirectory;

    #[test]
    fn record_without_start_state_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let guard = RunGuard::acquire(&directory.0)?;
        let identity = format!(
            "{} 2 3 {} {}",
            guard.boot.as_str(),
            guard.id.device,
            guard.id.inode
        );
        for prefix in ["1", "2", "2 unknown"] {
            std_fs::write(
                directory.0.join(RECORD_NAME),
                format!("{prefix} {identity}"),
            )?;
            assert_eq!(
                guard.start_state().err().map(|error| error.kind()),
                Some(ErrorKind::IdentityChanged)
            );
        }
        Ok(())
    }

    #[test]
    fn drop_unlocks_while_duplicate_is_open() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let guard = RunGuard::acquire(&directory.0)?;
        let duplicate = rustix::io::fcntl_dupfd_cloexec(&guard.lock.file, 0)?;
        assert_eq!(
            RunGuard::acquire(&directory.0)
                .err()
                .map(|error| error.kind()),
            Some(ErrorKind::Busy)
        );

        drop(guard);
        let _reacquired = RunGuard::acquire(&directory.0)?;
        drop(duplicate);
        Ok(())
    }

    #[test]
    fn rejected_filesystems_leave_no_run_lock() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let metadata = std_fs::metadata(&directory.0)?;
        let rejected = [
            0x6969,
            0x517b,
            0xff53_4d42,
            0xfe53_4d42,
            0x5346_414f,
            0x6b41_4653,
            0x7461_636f,
            0x6573_5546,
        ];
        let lock = directory.0.join(LOCK_NAME);
        for magic in rejected {
            let result = RunGuard::acquire_with(&directory.0, |held| {
                let held = held.metadata()?;
                assert_eq!((held.dev(), held.ino()), (metadata.dev(), metadata.ino()));
                Ok(magic)
            });
            assert_eq!(
                result.err().map(|error| error.kind()),
                Some(ErrorKind::NotAvailable)
            );
            assert!(!lock.try_exists()?);
        }
        let _guard = RunGuard::acquire_with(&directory.0, |_| Ok(0x0102_1994))?;
        assert!(std_fs::metadata(lock)?.is_file());
        Ok(())
    }

    #[test]
    fn replaced_pending_record_is_preserved() -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let guard = RunGuard::acquire(&directory.0)?;
        let pending = "pending";
        let path = directory.0.join(pending);
        let original = directory.0.join("original");
        let mut file = File::create_new(&path)?;
        let id = FileId::read(&file)?;
        std_fs::rename(&path, &original)?;
        std_fs::write(&path, b"replacement")?;

        let stamp = ProcessStamp {
            boot: guard.boot.clone(),
            pid: getpid(),
            start_time: 0,
        };
        let result = guard.publish_record(&mut file, pending, id, &stamp, || Ok(()));
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(ErrorKind::IdentityChanged)
        );
        assert!(!directory.0.join(RECORD_NAME).try_exists()?);
        guard.remove_pending(pending, id);
        assert_eq!(std_fs::read(&path)?.as_slice(), b"replacement");

        std_fs::remove_file(&path)?;
        std_fs::rename(original, &path)?;
        guard.remove_pending(pending, id);
        assert!(!path.try_exists()?);
        Ok(())
    }
}
