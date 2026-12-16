// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Handle-relative operations on a held file-system root.

use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
};

use crate::error::{Error, ErrorKind};

/// One native entry name, without a root, prefix or traversal component.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct EntryName(OsString);

impl EntryName {
    pub fn new(name: impl Into<OsString>) -> Result<Self, Error> {
        let name = name.into();
        let bytes = name.as_encoded_bytes();
        let component = Path::new(&name).components().next();
        let windows_alias = cfg!(windows)
            && (bytes.contains(&b':') || matches!(bytes.last().copied(), Some(b'.' | b' ')));
        if bytes.contains(&0)
            || windows_alias
            || !matches!(component, Some(Component::Normal(part)) if part == name.as_os_str())
        {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        Ok(Self(name))
    }

    pub fn as_os_str(&self) -> &OsStr {
        &self.0
    }
}

/// A volume and object identifier. Compare identities within the backend that
/// issued them while the objects are held. Identifiers can be reused after deletion.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObjectId {
    pub volume: u64,
    pub object: u128,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Metadata {
    pub id: ObjectId,
    pub kind: EntryKind,
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch, or `None` if unavailable.
    pub modified_ns: Option<i128>,
    /// The low nine Unix permission bits on backends that expose them.
    pub unix_mode: Option<u32>,
}

/// Synchronous operations scoped to a held root. Each lookup uses a held
/// parent and one entry name. Implementations must reject foreign handles and
/// prevent escapes from the root and access to excluded subtrees.
pub trait Tree: Send + Sync {
    type Dir: Send + Sync;
    type File: Send + Sync;
    type WriteFile: AsRef<Self::File> + Send + Sync;
    type Entries: Iterator<Item = Result<EntryName, Error>>;

    /// A backend-issued binding holding the source object, its parent and its name.
    type MoveSource: Send + Sync;

    fn root(&self) -> &Self::Dir;

    /// Open a directory without following a symbolic link.
    fn open_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::Dir, Error>;

    /// Create a directory exclusively. Existing entries are preserved.
    fn create_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error>;

    fn read_dir(&self, dir: &Self::Dir) -> Result<Self::Entries, Error>;

    fn dir_id(&self, dir: &Self::Dir) -> Result<ObjectId, Error>;

    /// Observe the held directory, including the root and its modification time.
    fn dir_metadata(&self, _dir: &Self::Dir) -> Result<Metadata, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    /// Observe the named entry itself, including a symbolic link if present.
    fn entry_metadata(&self, parent: &Self::Dir, name: &EntryName) -> Result<Metadata, Error>;

    /// Return the link target as stored. Callers must treat the target as data.
    fn read_link(&self, parent: &Self::Dir, name: &EntryName) -> Result<PathBuf, Error>;

    /// Open a regular file for reading without following a symbolic link.
    fn open_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::File, Error>;

    /// Open an existing regular file for reading and writing without following
    /// a link or truncating it.
    fn open_file_for_write(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<Self::WriteFile, Error>;

    /// Atomically create a new regular file, returning `AlreadyExists` for an
    /// occupied name without changing the existing entry.
    fn create_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::WriteFile, Error>;

    fn file_metadata(&self, file: &Self::File) -> Result<Metadata, Error>;

    /// Read at a byte offset. Short reads are allowed. A nonempty read at EOF returns zero.
    fn read_at(&self, file: &Self::File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error>;

    /// Write at a byte offset, returning the number of bytes accepted. Short writes are allowed.
    fn write_at(&self, file: &Self::WriteFile, offset: u64, data: &[u8]) -> Result<usize, Error>;

    fn set_len(&self, file: &Self::WriteFile, len: u64) -> Result<(), Error>;

    /// Set the low nine Unix permission bits through the held file handle.
    fn set_unix_mode(&self, file: &Self::WriteFile, mode: u32) -> Result<(), Error>;

    /// Synchronize data and final metadata through the writable file handle.
    fn sync_file(&self, file: &Self::WriteFile) -> Result<(), Error>;

    /// Synchronize directory entries through the held directory handle.
    fn sync_dir(&self, dir: &Self::Dir) -> Result<(), Error>;

    /// Bind the named entry itself, without following a symbolic link. The
    /// returned metadata describes the held source object. Compare identities
    /// while both handles are held if the source was checked through another handle.
    /// Binding pins the object. On Linux, a process running as the same user
    /// can still change its name if it bypasses the advisory locks.
    /// Return `NotAvailable` if a source binding cannot be captured.
    fn bind_move_source(
        &self,
        _parent: &Self::Dir,
        _name: &EntryName,
    ) -> Result<(Self::MoveSource, Metadata), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    /// Atomically move the bound source to a vacant name in the held destination
    /// parent. Preserve the source binding from validation through the mutation.
    /// Return `IdentityChanged` if the source name is absent or points to a different
    /// object. An occupied destination, including a dangling link, returns `AlreadyExists`.
    /// Return `NotAvailable` if either the source binding or atomic no-replace
    /// semantics cannot be guaranteed. These errors leave both names untouched.
    /// On Linux, RealTree rechecks the held source against its current name
    /// under the advisory lock. A same-user process that bypasses the lock and
    /// swaps the name between that check and the move is outside this guarantee.
    /// The caller must separately synchronize both parents to confirm the move.
    fn move_no_replace(
        &self,
        _source: &Self::MoveSource,
        _destination_parent: &Self::Dir,
        _destination: &EntryName,
    ) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    /// Atomically publish the staged regular file in the same held parent.
    /// Both names must still refer to the supplied handles, which must
    /// identify distinct files. A missing previous handle requires a vacant
    /// destination. A binding mismatch returns `IdentityChanged` and leaves
    /// both names untouched.
    ///
    /// Backends must exclude cooperating changes to the bindings through
    /// the replacement and return `NotAvailable` if they cannot. The
    /// replacement never unlinks the destination first. The caller
    /// synchronizes the parent after publication.
    fn replace_file(
        &self,
        _parent: &Self::Dir,
        _source: &EntryName,
        _staged: &Self::File,
        _destination: &EntryName,
        _previous: Option<&Self::File>,
    ) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    /// Remove a file or link without following the link or removing a directory.
    fn remove_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error>;

    /// Remove a regular file only if the name still refers to the held file.
    /// Exclude cooperating changes through removal. A missing or changed name
    /// returns `IdentityChanged`. The caller synchronizes the parent.
    fn remove_file_checked(
        &self,
        _parent: &Self::Dir,
        _name: &EntryName,
        _file: &Self::File,
    ) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    /// Remove an empty directory.
    fn remove_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error>;

    /// Return the number of bytes available to the caller on this volume.
    fn free_space(&self, dir: &Self::Dir) -> Result<u64, Error>;
}

/// Confirm a file and its name after the final write and metadata changes.
pub fn sync_file_and_parent<T: Tree + ?Sized>(
    tree: &T,
    file: &T::WriteFile,
    parent: &T::Dir,
) -> Result<(), Error> {
    tree.sync_file(file)?;
    tree.sync_dir(parent)
}

/// Confirm newly created directories from the innermost child out through its
/// existing ancestor. All handles must be supplied in that order.
pub fn sync_directories<T: Tree + ?Sized>(
    tree: &T,
    inner_to_outer: &[&T::Dir],
) -> Result<(), Error> {
    for dir in inner_to_outer {
        tree.sync_dir(dir)?;
    }
    Ok(())
}

/// Confirm a move by synchronizing the destination parent, then the source
/// parent. For a move within one directory, a single `Tree::sync_dir` suffices.
pub fn sync_move_parents<T: Tree + ?Sized>(
    tree: &T,
    source_parent: &T::Dir,
    destination_parent: &T::Dir,
) -> Result<(), Error> {
    tree.sync_dir(destination_parent)?;
    tree.sync_dir(source_parent)
}

#[cfg(target_os = "linux")]
pub use crate::linux::RealTree;

/// Stub for platforms without a native tree connection.
#[cfg(not(target_os = "linux"))]
#[derive(Debug)]
pub enum RealTree {}

#[cfg(not(target_os = "linux"))]
impl RealTree {
    /// Return `NotAvailable` before probing or modifying the supplied root.
    pub fn open(_root: &Path) -> Result<Self, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }
}
