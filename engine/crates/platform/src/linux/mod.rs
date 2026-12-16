// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Linux implementation of the rooted filesystem and lock interfaces.

mod locks;
mod probe;
pub mod process;

#[cfg(test)]
#[path = "../../tests/support/test_root.rs"]
mod test_root;

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    io,
    os::{fd::OwnedFd, unix::ffi::OsStringExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use cap_std::{
    ambient_authority,
    fs::{self, Dir, FileExt, MetadataExt},
};
use rustix::{
    fs::{self as sys, FlockOperation, Mode, OFlags, RenameFlags, ResolveFlags},
    io::Errno,
    process::geteuid,
};

use crate::{
    error::{Error, ErrorKind},
    tree::{EntryKind, EntryName, Metadata, ObjectId, Tree},
};

pub use locks::{LockGuard, LockMode};
pub use probe::{MountInfo, RootProbe};

const CONTROL_DIR: &str = ".impluvium";
const PROBE_PREFIX: &str = ".impluvium-probe-";

/// A held directory issued by one tree.
#[derive(Debug)]
pub struct Directory {
    owner: Arc<()>,
    handle: Arc<Dir>,
}

/// A held regular file issued by one tree.
#[derive(Debug)]
pub struct File {
    owner: Arc<()>,
    handle: fs::File,
}

/// A held regular file with write access.
#[derive(Debug)]
pub struct WriteFile(File);

impl AsRef<File> for WriteFile {
    fn as_ref(&self) -> &File {
        &self.0
    }
}

/// A source entry, its exact object, and the directory and name used to bind it.
#[derive(Debug)]
pub struct MoveSource {
    owner: Arc<()>,
    parent: Arc<Dir>,
    name: EntryName,
    entry: fs::File,
}

/// Directory iteration scoped to the issuing tree's payload namespace.
#[derive(Debug)]
pub struct Entries {
    parent: Arc<Dir>,
    inner: fs::ReadDir,
}

impl Iterator for Entries {
    type Item = Result<EntryName, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let item = self.inner.next()?.map_err(Error::from).and_then(|entry| {
                let name = EntryName::new(entry.file_name())?;
                if is_protected(&self.parent, &name)? {
                    return Ok(None);
                }
                Ok(Some(name))
            });
            match item {
                Ok(None) => continue,
                Ok(Some(name)) => return Some(Ok(name)),
                Err(error) => return Some(Err(error)),
            }
        }
    }
}

/// A native directory capability. See the filesystem contract for the
/// cooperation required of processes that can change managed names.
#[derive(Debug)]
pub struct RealTree {
    root: Directory,
    mount: MountInfo,
}

impl RealTree {
    /// Hold an existing root. Active, write-based capability probes are separate.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let handle = Dir::open_ambient_dir(root, ambient_authority())?;
        let mount = MountInfo::read(&handle)?;
        // Check the lookup primitive before exposing any writable operations.
        open_child(
            &handle,
            OsStr::new("."),
            OFlags::PATH | OFlags::DIRECTORY,
            Mode::empty(),
        )?;
        Ok(Self {
            root: Directory {
                owner: Arc::new(()),
                handle: Arc::new(handle),
            },
            mount,
        })
    }

    fn check_owner(&self, owner: &Arc<()>) -> Result<(), Error> {
        if Arc::ptr_eq(&self.root.owner, owner) {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::InvalidInput))
        }
    }

    fn directory<'a>(&self, dir: &'a Directory) -> Result<&'a Dir, Error> {
        self.check_owner(&dir.owner)?;
        Ok(&dir.handle)
    }

    fn parent<'a>(&self, parent: &'a Directory, name: &EntryName) -> Result<&'a Dir, Error> {
        let parent = self.directory(parent)?;
        if is_protected(parent, name)? {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        Ok(parent)
    }

    fn file<'a>(&self, file: &'a File) -> Result<&'a fs::File, Error> {
        self.check_owner(&file.owner)?;
        Ok(&file.handle)
    }

    fn open_regular(
        &self,
        parent: &Directory,
        name: &EntryName,
        access: OFlags,
    ) -> Result<File, Error> {
        let parent = self.directory(parent)?;
        let entry = open_payload_entry(parent, name)?;
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            return Err(Error::new(ErrorKind::IsADirectory));
        }
        if !metadata.is_file() {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let fd = open_child(
            parent,
            name.as_os_str(),
            access | OFlags::NONBLOCK,
            Mode::empty(),
        )?;
        let handle = fs::File::from_std(fd.into());
        if object_id(&handle.metadata()?) != object_id(&metadata) {
            return Err(Error::new(ErrorKind::IdentityChanged));
        }
        Ok(File {
            owner: Arc::clone(&self.root.owner),
            handle,
        })
    }

    fn remove(&self, parent: &Directory, name: &EntryName, directory: bool) -> Result<(), Error> {
        let dir = self.directory(parent)?;
        let _guard = lock_namespace(dir)?;
        let _entry = open_payload_entry(dir, name)?;
        if directory {
            dir.remove_dir(name.as_os_str())?;
        } else {
            dir.remove_file(name.as_os_str())?;
        }
        Ok(())
    }
}

impl Tree for RealTree {
    type Dir = Directory;
    type File = File;
    type WriteFile = WriteFile;
    type Entries = Entries;
    type MoveSource = MoveSource;

    fn root(&self) -> &Directory {
        &self.root
    }

    fn open_dir(&self, parent: &Directory, name: &EntryName) -> Result<Directory, Error> {
        let entry = open_payload_entry(self.directory(parent)?, name)?;
        if !entry.metadata()?.is_dir() {
            return Err(Error::new(ErrorKind::NotADirectory));
        }
        Ok(Directory {
            owner: Arc::clone(&self.root.owner),
            handle: Arc::new(Dir::from_std_file(entry.into_std())),
        })
    }

    fn create_dir(&self, parent: &Directory, name: &EntryName) -> Result<(), Error> {
        self.parent(parent, name)?.create_dir(name.as_os_str())?;
        Ok(())
    }

    fn read_dir(&self, dir: &Directory) -> Result<Entries, Error> {
        let inner = self.directory(dir)?.entries()?;
        Ok(Entries {
            parent: Arc::clone(&dir.handle),
            inner,
        })
    }

    fn dir_id(&self, dir: &Directory) -> Result<ObjectId, Error> {
        Ok(object_id(&self.directory(dir)?.dir_metadata()?))
    }

    fn entry_metadata(&self, parent: &Directory, name: &EntryName) -> Result<Metadata, Error> {
        let entry = open_payload_entry(self.directory(parent)?, name)?;
        Ok(tree_metadata(&entry.metadata()?))
    }

    fn read_link(&self, parent: &Directory, name: &EntryName) -> Result<PathBuf, Error> {
        let entry = open_payload_entry(self.directory(parent)?, name)?;
        if !entry.metadata()?.is_symlink() {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let target = sys::readlinkat(&entry, "", Vec::new()).map_err(errno)?;
        Ok(OsString::from_vec(target.into_bytes()).into())
    }

    fn open_file(&self, parent: &Directory, name: &EntryName) -> Result<File, Error> {
        self.open_regular(parent, name, OFlags::RDONLY)
    }

    fn open_file_for_write(
        &self,
        parent: &Directory,
        name: &EntryName,
    ) -> Result<WriteFile, Error> {
        self.open_regular(parent, name, OFlags::RDWR).map(WriteFile)
    }

    fn create_file(&self, parent: &Directory, name: &EntryName) -> Result<WriteFile, Error> {
        let fd = open_child(
            self.parent(parent, name)?,
            name.as_os_str(),
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )?;
        Ok(WriteFile(File {
            owner: Arc::clone(&self.root.owner),
            handle: fs::File::from_std(fd.into()),
        }))
    }

    fn file_metadata(&self, file: &File) -> Result<Metadata, Error> {
        Ok(tree_metadata(&self.file(file)?.metadata()?))
    }

    fn read_at(&self, file: &File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        Ok(self.file(file)?.read_at(buffer, offset)?)
    }

    fn write_at(&self, file: &WriteFile, offset: u64, data: &[u8]) -> Result<usize, Error> {
        Ok(self.file(file.as_ref())?.write_at(data, offset)?)
    }

    fn set_len(&self, file: &WriteFile, len: u64) -> Result<(), Error> {
        self.file(file.as_ref())?.set_len(len)?;
        Ok(())
    }

    fn set_unix_mode(&self, file: &WriteFile, mode: u32) -> Result<(), Error> {
        let handle = self.file(file.as_ref())?;
        if mode & !0o777 != 0 {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        sys::fchmod(handle, Mode::from_bits_truncate(mode)).map_err(errno)
    }

    fn sync_file(&self, file: &WriteFile) -> Result<(), Error> {
        self.file(file.as_ref())?.sync_all()?;
        Ok(())
    }

    fn sync_dir(&self, dir: &Directory) -> Result<(), Error> {
        sys::fsync(open_directory_io(self.directory(dir)?)?).map_err(errno)
    }

    fn bind_move_source(
        &self,
        parent: &Directory,
        name: &EntryName,
    ) -> Result<(MoveSource, Metadata), Error> {
        let entry = open_payload_entry(self.directory(parent)?, name)?;
        let metadata = tree_metadata(&entry.metadata()?);
        Ok((
            MoveSource {
                owner: Arc::clone(&self.root.owner),
                parent: Arc::clone(&parent.handle),
                name: name.clone(),
                entry,
            },
            metadata,
        ))
    }

    fn move_no_replace(
        &self,
        source: &MoveSource,
        destination_parent: &Directory,
        destination: &EntryName,
    ) -> Result<(), Error> {
        self.check_owner(&source.owner)?;
        let destination_dir = self.parent(destination_parent, destination)?;
        self.mount.require_local()?;
        require_owned_dir(&source.parent)?;

        // Every RealTree operation that can take away this name locks the same
        // directory inode, including calls through another tree or process.
        let _guard = lock_namespace(&source.parent)?;
        if is_protected(&source.parent, &source.name)? {
            return Err(Error::new(ErrorKind::IdentityChanged));
        }
        let source_name = source.name.as_os_str();
        let current = open_entry(&source.parent, &source.name).map_err(move_source_error)?;
        let current_metadata = current.metadata()?;
        let bound_metadata = source.entry.metadata()?;
        if object_id(&current_metadata) != object_id(&bound_metadata) {
            return Err(Error::new(ErrorKind::IdentityChanged));
        }

        sys::renameat_with(
            &*source.parent,
            source_name,
            destination_dir,
            destination.as_os_str(),
            RenameFlags::NOREPLACE,
        )
        .map_err(|error| rename_error(error, &self.root.handle, &bound_metadata, destination_dir))
    }

    fn remove_file(&self, parent: &Directory, name: &EntryName) -> Result<(), Error> {
        self.remove(parent, name, false)
    }

    fn remove_dir(&self, parent: &Directory, name: &EntryName) -> Result<(), Error> {
        self.remove(parent, name, true)
    }

    fn free_space(&self, dir: &Directory) -> Result<u64, Error> {
        let stats = sys::fstatvfs(self.directory(dir)?).map_err(errno)?;
        Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
    }
}

fn object_id(metadata: &fs::Metadata) -> ObjectId {
    ObjectId {
        volume: metadata.dev(),
        object: u128::from(metadata.ino()),
    }
}

fn tree_metadata(metadata: &fs::Metadata) -> Metadata {
    let kind = if metadata.is_file() {
        EntryKind::File
    } else if metadata.is_dir() {
        EntryKind::Directory
    } else if metadata.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    };
    Metadata {
        id: object_id(metadata),
        kind,
        len: metadata.len(),
        unix_mode: Some(metadata.mode() & 0o777),
    }
}

fn metadata_if_present(dir: &Dir, name: &OsStr) -> Result<Option<fs::Metadata>, Error> {
    match dir.symlink_metadata(name) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn is_reserved_name(name: &EntryName) -> bool {
    let bytes = name.as_os_str().as_encoded_bytes();
    bytes.eq_ignore_ascii_case(CONTROL_DIR.as_bytes())
        || bytes
            .get(..PROBE_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PROBE_PREFIX.as_bytes()))
}

fn is_protected(dir: &Dir, name: &EntryName) -> Result<bool, Error> {
    if is_reserved_name(name) {
        return Ok(true);
    }
    // The lookup also covers aliases whose equivalence is decided by the
    // filesystem, such as a casefolded spelling or an alternate short name.
    let Some(control) = metadata_if_present(dir, OsStr::new(CONTROL_DIR))? else {
        return Ok(false);
    };
    Ok(metadata_if_present(dir, name.as_os_str())?
        .is_some_and(|entry| object_id(&entry) == object_id(&control)))
}

fn open_child(dir: &Dir, name: &OsStr, flags: OFlags, mode: Mode) -> Result<OwnedFd, Error> {
    sys::openat2(
        dir,
        name,
        flags | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode,
        ResolveFlags::BENEATH | ResolveFlags::NO_XDEV,
    )
    .map_err(errno)
}

fn open_entry(dir: &Dir, name: &EntryName) -> Result<fs::File, Error> {
    let fd = open_child(dir, name.as_os_str(), OFlags::PATH, Mode::empty())?;
    Ok(fs::File::from_std(fd.into()))
}

fn open_payload_entry(dir: &Dir, name: &EntryName) -> Result<fs::File, Error> {
    if is_reserved_name(name) {
        return Err(Error::new(ErrorKind::PermissionDenied));
    }
    let entry = open_entry(dir, name)?;
    if let Some(control) = metadata_if_present(dir, OsStr::new(CONTROL_DIR))?
        && object_id(&entry.metadata()?) == object_id(&control)
    {
        return Err(Error::new(ErrorKind::PermissionDenied));
    }
    Ok(entry)
}

fn open_directory_io(dir: &Dir) -> Result<OwnedFd, Error> {
    open_child(
        dir,
        OsStr::new("."),
        OFlags::RDONLY | OFlags::DIRECTORY,
        Mode::empty(),
    )
}

fn lock_namespace(dir: &Dir) -> Result<OwnedFd, Error> {
    let fd = open_directory_io(dir)?;
    sys::flock(&fd, FlockOperation::NonBlockingLockExclusive).map_err(errno)?;
    Ok(fd)
}

fn require_owned_dir(dir: &Dir) -> Result<(), Error> {
    let metadata = dir.dir_metadata()?;
    if metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o022 != 0 {
        return Err(Error::new(ErrorKind::NotAvailable));
    }
    Ok(())
}

fn move_source_error(error: Error) -> Error {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::CrossDevice => {
            // A mount covering the old source is also a changed binding.
            Error::new(ErrorKind::IdentityChanged)
        }
        _ => error,
    }
}

fn rename_error(error: Errno, root: &Dir, source: &fs::Metadata, destination: &Dir) -> Error {
    let kind = match error {
        Errno::INVAL => {
            // Linux uses EINVAL for both a directory cycle and unsupported RENAME_NOREPLACE.
            if source.is_dir()
                && is_at_or_below(root, destination, object_id(source)).unwrap_or(false)
            {
                ErrorKind::InvalidInput
            } else {
                ErrorKind::NotAvailable
            }
        }
        Errno::NOSYS | Errno::OPNOTSUPP => ErrorKind::NotAvailable,
        Errno::NOENT => ErrorKind::IdentityChanged,
        _ => return errno(error),
    };
    Error::from_io(kind, error.into())
}

fn is_at_or_below(root: &Dir, destination: &Dir, source_id: ObjectId) -> Result<bool, Error> {
    let root_id = object_id(&root.dir_metadata()?);
    let mut visited = HashSet::new();
    let mut parent = None;
    loop {
        let directory = parent.as_ref().unwrap_or(destination);
        let id = object_id(&directory.dir_metadata()?);
        if id == source_id {
            return Ok(true);
        }
        if id == root_id || !visited.insert(id) {
            return Ok(false);
        }

        // Allow this parent step on the same mount. The root check bounds the walk.
        let fd = sys::openat2(
            directory,
            "..",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
            ResolveFlags::NO_XDEV,
        )
        .map_err(errno)?;
        parent = Some(Dir::from_std_file(fd.into()));
    }
}

fn errno(error: Errno) -> Error {
    if error == Errno::NOSYS {
        return Error::from_io(ErrorKind::NotAvailable, error.into());
    }
    Error::from(io::Error::from(error))
}

#[cfg(test)]
mod tests {
    use super::{
        EntryName, Errno, Error, ErrorKind, RealTree, Tree, is_at_or_below, rename_error,
        test_root::TestRoot,
    };

    #[test]
    fn rename_einval_for_unrelated_destination_is_not_available() -> Result<(), Error> {
        let fixture = TestRoot::new()?;
        let tree = RealTree::open(&fixture.0)?;
        let root = tree.root();
        let source = EntryName::new("source")?;
        let destination = EntryName::new("destination")?;
        tree.create_dir(root, &source)?;
        tree.create_dir(root, &destination)?;
        let (source, metadata) = tree.bind_move_source(root, &source)?;
        let destination = tree.open_dir(root, &destination)?;
        assert!(!is_at_or_below(
            &root.handle,
            &destination.handle,
            metadata.id
        )?);

        let error = rename_error(
            Errno::INVAL,
            &root.handle,
            &source.entry.metadata()?,
            &destination.handle,
        );
        assert_eq!(error.kind(), ErrorKind::NotAvailable);
        Ok(())
    }
}
