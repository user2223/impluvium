// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::sync::atomic::{AtomicU64, Ordering};

use impluvium_platform::{
    error::{Error as PlatformError, ErrorKind},
    tree::{EntryName, Tree, sync_file_and_parent, sync_move_parents},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::codec::{FORMAT, decode, encode, version};
use crate::{Error, Result};

/// A bounded JSON metadata record with a versioned outer object.
pub trait LocalRecord: Serialize + DeserializeOwned {
    const MAX_BYTES: usize = 64 * 1024;

    fn validate(&self) -> Result<()> {
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<T> {
    format: u32,
    data: T,
}

impl<T: LocalRecord> Record<T> {
    fn read(bytes: &[u8]) -> Result<T> {
        version(bytes)?;
        let record: Self = decode(bytes)?;
        record.data.validate()?;
        Ok(record.data)
    }

    fn encode(data: &T) -> Result<Vec<u8>> {
        let bytes = encode(&Record {
            format: FORMAT,
            data,
        })?;
        if bytes.len() > T::MAX_BYTES {
            return Err(Error::SizeLimit);
        }
        Ok(bytes)
    }
}

/// Synchronous state I/O. Callers hold the lock covering the affected records
/// and supply directories from the control namespace.
pub struct Store<'a, T: Tree> {
    tree: &'a T,
}

impl<'a, T: Tree> Store<'a, T> {
    pub fn new(tree: &'a T) -> Self {
        Self { tree }
    }

    pub fn tree(&self) -> &'a T {
        self.tree
    }

    pub fn read<R: LocalRecord>(&self, dir: &T::Dir, name: &EntryName) -> Result<Option<R>> {
        self.open_record(dir, name)
            .map(|record| record.map(|(_, data)| data))
    }

    pub fn write<R: LocalRecord>(&self, dir: &T::Dir, name: &EntryName, data: &R) -> Result<()> {
        data.validate()?;
        let previous = self.open_record::<R>(dir, name)?;
        let bytes = Record::<R>::encode(data)?;
        self.publish(dir, name, previous.as_ref().map(|(file, _)| file), |file| {
            write_all(self.tree, file, 0, &bytes)
        })
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn record_size<R: LocalRecord>(&self, data: &R) -> Result<u64> {
        data.validate()?;
        Ok(Record::<R>::encode(data)?.len() as u64)
    }

    pub(crate) fn confirm<R: LocalRecord>(&self, dir: &T::Dir, name: &EntryName) -> Result<R> {
        let file = self.tree.open_file_for_write(dir, name)?;
        let data = Record::<R>::read(&read_bounded(self.tree, file.as_ref(), R::MAX_BYTES)?)?;
        sync_file_and_parent(self.tree, &file, dir)?;
        Ok(data)
    }

    fn open_record<R: LocalRecord>(
        &self,
        dir: &T::Dir,
        name: &EntryName,
    ) -> Result<Option<(T::File, R)>> {
        let Some(file) = self.open_file(dir, name)? else {
            return Ok(None);
        };
        let data = Record::<R>::read(&read_bounded(self.tree, &file, R::MAX_BYTES)?)?;
        Ok(Some((file, data)))
    }

    pub(crate) fn open_file(&self, dir: &T::Dir, name: &EntryName) -> Result<Option<T::File>> {
        match self.tree.open_file(dir, name) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Rejects different bytes at the same name and confirms any missing barriers
    /// on a retry after publication.
    pub(crate) fn write_immutable(
        &self,
        dir: &T::Dir,
        name: &EntryName,
        bytes: &[u8],
        limit: usize,
    ) -> Result<()> {
        if bytes.len() > limit {
            return Err(Error::SizeLimit);
        }
        match self.tree.open_file_for_write(dir, name) {
            Ok(file) => {
                if read_bounded(self.tree, file.as_ref(), limit)? != bytes {
                    return Err(Error::BindingMismatch);
                }
                Ok(sync_file_and_parent(self.tree, &file, dir)?)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                self.publish(dir, name, None, |file| write_all(self.tree, file, 0, bytes))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn publish(
        &self,
        dir: &T::Dir,
        name: &EntryName,
        previous: Option<&T::File>,
        stage: impl FnOnce(&T::WriteFile) -> Result<()>,
    ) -> Result<()> {
        let (temporary, file) = temporary_file(self.tree, dir)?;
        let result = (|| {
            stage(&file)?;
            self.tree.sync_file(&file)?;
            if let Some(previous) = previous {
                self.tree
                    .replace_file(dir, &temporary, file.as_ref(), name, Some(previous))?;
            } else {
                let (source, metadata) = self.tree.bind_move_source(dir, &temporary)?;
                if metadata.id != self.tree.file_metadata(file.as_ref())?.id {
                    return Err(PlatformError::new(ErrorKind::IdentityChanged).into());
                }
                self.tree.move_no_replace(&source, dir, name)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            let cleanup = self
                .tree
                .remove_file_checked(dir, &temporary, file.as_ref())
                .and_then(|()| self.tree.sync_dir(dir));
            if let Err(cleanup) = cleanup
                && !matches!(
                    cleanup.kind(),
                    ErrorKind::IdentityChanged | ErrorKind::NotFound
                )
            {
                tracing::warn!(error = %cleanup, "failed to remove staged state file");
            }
            return Err(error);
        }
        Ok(self.tree.sync_dir(dir)?)
    }

    /// Create any missing directories and confirm them from inside out.
    /// The caller is responsible for previously publishing the supplied parent.
    pub fn ensure_dirs(&self, parent: &T::Dir, names: &[EntryName]) -> Result<T::Dir> {
        let (name, rest) = names
            .split_first()
            .ok_or(Error::InvalidMetadata("empty directory path"))?;
        let dir = match self.tree.open_dir(parent, name) {
            Ok(dir) => dir,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                match self.tree.create_dir(parent, name) {
                    Ok(()) => (),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error.into()),
                }
                self.tree.open_dir(parent, name)?
            }
            Err(error) => return Err(error.into()),
        };
        let leaf = if rest.is_empty() {
            self.tree.sync_dir(&dir)?;
            dir
        } else {
            self.ensure_dirs(&dir, rest)?
        };
        self.tree.sync_dir(parent)?;
        Ok(leaf)
    }
}

fn temporary_file<T: Tree>(tree: &T, dir: &T::Dir) -> Result<(EntryName, T::WriteFile)> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    for _ in 0..256 {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let name = EntryName::new(format!(".state-{}-{sequence}.tmp", std::process::id()))?;
        match tree.create_file(dir, &name) {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
    }
    Err(PlatformError::new(ErrorKind::AlreadyExists).into())
}

/// Read a regular file exactly to its observed size. A larger file, short
/// read, or size change during the read is an error.
pub fn read_bounded<T: Tree>(tree: &T, file: &T::File, limit: usize) -> Result<Vec<u8>> {
    let len = tree.file_metadata(file)?.len;
    let size = usize::try_from(len).map_err(|_| Error::SizeLimit)?;
    if size > limit {
        return Err(Error::SizeLimit);
    }
    let mut bytes = vec![0; size];
    let mut remaining = bytes.as_mut_slice();
    let mut offset = 0;
    while !remaining.is_empty() {
        let read = tree.read_at(file, offset, remaining)?;
        if read == 0 {
            return Err(Error::InvalidMetadata("truncated file"));
        }
        remaining = remaining
            .get_mut(read..)
            .ok_or(Error::InvalidMetadata("invalid read size"))?;
        offset += read as u64;
    }
    if tree.read_at(file, len, &mut [0])? != 0 {
        return Err(if size == limit {
            Error::SizeLimit
        } else {
            Error::InvalidMetadata("file grew during read")
        });
    }
    Ok(bytes)
}

pub(crate) fn write_all<T: Tree>(
    tree: &T,
    file: &T::WriteFile,
    mut offset: u64,
    mut bytes: &[u8],
) -> Result<()> {
    while !bytes.is_empty() {
        let written = tree.write_at(file, offset, bytes)?;
        if written == 0 {
            return Err(PlatformError::new(ErrorKind::Io).into());
        }
        bytes = bytes
            .get(written..)
            .ok_or_else(|| PlatformError::new(ErrorKind::Io))?;
        offset = offset.checked_add(written as u64).ok_or(Error::SizeLimit)?;
    }
    Ok(())
}

/// Publish a checked move to an already durable destination directory.
pub fn move_no_replace_synced<T: Tree>(
    tree: &T,
    source_parent: &T::Dir,
    source: &T::MoveSource,
    destination_parent: &T::Dir,
    destination: &EntryName,
) -> Result<()> {
    tree.move_no_replace(source, destination_parent, destination)?;
    Ok(sync_move_parents(tree, source_parent, destination_parent)?)
}
