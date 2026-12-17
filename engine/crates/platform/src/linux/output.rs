// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Held output parents and exclusive, same-directory publication.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    os::fd::OwnedFd,
    path::Path,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use rustix::{
    fs::{self, AtFlags, Mode, OFlags, RenameFlags},
    io::Errno,
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Read a regular control file with a byte limit. A symlink at the file name is rejected.
pub fn read_control_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let fd = fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular control file"));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("control file exceeds its byte limit"));
    }
    Ok(bytes)
}

/// An output name relative to a held parent directory.
pub struct OutputPath {
    parent: OwnedFd,
    name: OsString,
}

impl OutputPath {
    pub fn open(path: &Path) -> io::Result<Self> {
        let bytes = path.as_os_str().as_encoded_bytes();
        if bytes.ends_with(b"/") || bytes.ends_with(b"/.") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an output file name",
            ));
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an output file name",
            ));
        };
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let parent = fs::open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        Ok(Self {
            parent,
            name: name.into(),
        })
    }

    /// Compare names using parent identity, including through directory aliases.
    pub fn same_name(&self, other: &Self) -> io::Result<bool> {
        if self.name != other.name {
            return Ok(false);
        }
        let left = fs::fstat(&self.parent)?;
        let right = fs::fstat(&other.parent)?;
        Ok((left.st_dev, left.st_ino) == (right.st_dev, right.st_ino))
    }

    /// Require the destination name to be vacant, including dangling symlinks.
    pub fn require_vacant(&self) -> io::Result<()> {
        match fs::statat(&self.parent, &self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "output destination is occupied",
            )),
            Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn stage(&self, other: &Self) -> io::Result<StagedFile<'_>> {
        for _ in 0..128 {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let name = OsString::from(format!(".impluvium-manifest-{}-{id}.tmp", process::id()));
            if name == self.name || name == other.name {
                continue;
            }
            match fs::openat(
                &self.parent,
                &name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            ) {
                Ok(file) => {
                    return Ok(StagedFile {
                        output: self,
                        file,
                        name: Some(name),
                    });
                }
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a temporary output name",
        ))
    }

    fn unlink(&self, name: &OsStr) -> io::Result<()> {
        loop {
            match fs::unlinkat(&self.parent, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => return Ok(()),
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// A temporary file that is removed on drop until it is published.
pub struct StagedFile<'a> {
    output: &'a OutputPath,
    file: OwnedFd,
    name: Option<OsString>,
}

impl StagedFile<'_> {
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        Ok(rustix::io::write(&self.file, bytes)?)
    }

    pub fn sync(&self) -> io::Result<()> {
        Ok(fs::fsync(&self.file)?)
    }

    pub fn publish(&mut self) -> io::Result<()> {
        let name = self
            .name
            .as_ref()
            .ok_or_else(|| io::Error::other("missing staged name"))?;
        fs::renameat_with(
            &self.output.parent,
            name,
            &self.output.parent,
            &self.output.name,
            RenameFlags::NOREPLACE,
        )?;
        self.name = None;
        Ok(())
    }

    pub fn sync_parent(&self) -> io::Result<()> {
        Ok(fs::fsync(&self.output.parent)?)
    }

    /// Remove the published file after checking its identity in the caller's
    /// output directory, then sync the removal.
    pub fn remove_published(&self) -> io::Result<()> {
        if self.name.is_some() {
            return Err(io::Error::other("output file has not been published"));
        }
        let expected = fs::fstat(&self.file)?;
        match fs::statat(
            &self.output.parent,
            &self.output.name,
            AtFlags::SYMLINK_NOFOLLOW,
        ) {
            Ok(found) => {
                if (found.st_dev, found.st_ino) != (expected.st_dev, expected.st_ino) {
                    return Err(io::Error::other("published output identity changed"));
                }
                self.output.unlink(&self.output.name)?;
            }
            Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
        self.sync_parent()
    }
}

impl Drop for StagedFile<'_> {
    fn drop(&mut self) {
        if let Some(name) = &self.name {
            let _ = self.output.unlink(name);
        }
    }
}
