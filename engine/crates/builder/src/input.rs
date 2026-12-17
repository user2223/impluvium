// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    ffi::OsStr,
    fmt, io,
    sync::{Mutex, PoisonError},
};

use impluvium_platform::{
    error::{Error as TreeError, ErrorKind},
    tree::{EntryName, Metadata, Tree},
};
use impluvium_protocol::{decode::Diagnostic, manifest::Profile};

use crate::{
    snapshot::{Snapshot, source_changed},
    walk::{self, InventoryError, Rejection, RejectionReason},
};

/// A classified source entry.
#[derive(Debug, Eq, PartialEq)]
pub enum InputKind {
    File,
    Directory,
    Symlink { target: String },
}

/// One entry listed under the source root.
#[derive(Debug)]
pub struct InputEntry {
    pub(crate) path: String,
    pub(crate) kind: InputKind,
    pub(crate) snapshot: Snapshot,
    pub(crate) warning: Option<Diagnostic>,
}

impl InputEntry {
    /// Root-relative UTF-8 path with slash separators.
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn kind(&self) -> &InputKind {
        &self.kind
    }

    pub fn metadata(&self) -> Metadata {
        self.snapshot.metadata()
    }

    pub fn warning(&self) -> Option<Diagnostic> {
        self.warning
    }
}

/// A complete inventory that passed final source verification.
#[derive(Debug)]
pub struct Inventory {
    entries: Vec<InputEntry>,
}

impl Inventory {
    /// List and verify the source root without streaming file contents.
    pub fn scan<T: Tree + ?Sized>(tree: &T, profile: Profile) -> Result<Self, InventoryError> {
        Self::begin(tree, profile)?.finish()
    }

    /// Begin a provisional scan for callers that stream file contents before finishing.
    pub fn begin<T: Tree + ?Sized>(
        tree: &T,
        profile: Profile,
    ) -> Result<InputScan<'_, T>, InventoryError> {
        let (root_snapshot, entries) = walk::collect(tree, profile)?;
        Ok(InputScan {
            tree,
            root_snapshot,
            entries,
            read_rejection: Mutex::new(None),
        })
    }

    /// All listed entries, including directories, in ascending path byte order.
    pub fn entries(&self) -> &[InputEntry] {
        &self.entries
    }
}

/// A listing and read session that must finish before its output can be used.
#[must_use = "call finish to verify the scan"]
pub struct InputScan<'a, T: Tree + ?Sized> {
    tree: &'a T,
    root_snapshot: Snapshot,
    entries: Vec<InputEntry>,
    read_rejection: Mutex<Option<Rejection>>,
}

impl<T: Tree + ?Sized> InputScan<'_, T> {
    /// Entries in ascending path byte order, pending final source verification.
    pub fn provisional_entries(&self) -> &[InputEntry] {
        &self.entries
    }

    /// Recheck the source from the held root and return the verified inventory.
    pub fn finish(mut self) -> Result<Inventory, InventoryError> {
        if let Some(rejection) = self
            .read_rejection
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            return Err(InventoryError::single(rejection.path, rejection.reason));
        }
        let leaves = self
            .entries
            .iter()
            .filter(|entry| entry.kind != InputKind::Directory);
        let directories = self
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.kind == InputKind::Directory);
        for entry in leaves.chain(directories) {
            self.verify_entry(entry)
                .map_err(|error| InventoryError::single(entry.path(), error.into()))?;
        }
        self.check_root()
            .map_err(|error| InventoryError::single("", error.into()))?;
        Ok(Inventory {
            entries: self.entries,
        })
    }

    fn check_root(&self) -> Result<(), TreeError> {
        self.root_snapshot
            .check(self.tree.dir_metadata(self.tree.root())?)
    }

    fn verify_entry(&self, entry: &InputEntry) -> Result<(), TreeError> {
        let (parent, parent_snapshot, name) = self.open_parent(entry.path())?;
        let parent = parent.as_ref().unwrap_or_else(|| self.tree.root());
        match &entry.kind {
            InputKind::File => {
                let _file = entry.snapshot.open_file(self.tree, parent, &name)?;
                entry
                    .snapshot
                    .check(self.tree.entry_metadata(parent, &name)?)?;
            }
            InputKind::Directory => {
                entry.snapshot.open_directory(self.tree, parent, &name)?;
            }
            InputKind::Symlink { target } => {
                let current =
                    entry
                        .snapshot
                        .read_link(self.tree, parent, parent_snapshot, &name)?;
                if current.as_os_str() != OsStr::new(target) {
                    return Err(TreeError::new(ErrorKind::IdentityChanged));
                }
            }
        }
        parent_snapshot.check(self.tree.dir_metadata(parent)?)
    }

    fn entry(&self, path: &str) -> Option<&InputEntry> {
        self.entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
            .ok()
            .and_then(|index| self.entries.get(index))
    }

    /// Stream a listed file through a caller-supplied, nonempty buffer.
    ///
    /// Keep all output provisional until [Self::finish] succeeds.
    pub fn read_file(
        &self,
        path: &str,
        buffer: &mut [u8],
        mut consume: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), ReadError> {
        let result = self.read(path, buffer, &mut consume);
        self.record_read(path, result)
    }

    /// Read up to one buffer of a listed regular file through its held root.
    /// The prefix has the same source checks as a full read and remains provisional.
    pub fn read_prefix(&self, path: &str, buffer: &mut [u8]) -> Result<usize, ReadError> {
        let result = (|| {
            let (expected, file) = self.open_listed_file(path, buffer.is_empty())?;
            let len = expected.metadata().len;
            let limit = buffer.len().min(usize::try_from(len).unwrap_or(usize::MAX));
            let mut offset = 0;
            while offset < limit {
                let request = buffer
                    .get_mut(offset..limit)
                    .ok_or(ReadErrorKind::SourceChanged)?;
                let count = read_at(self.tree, &file, offset as u64, request)?;
                if count == 0 || count > request.len() {
                    return Err(ReadErrorKind::SourceChanged);
                }
                offset += count;
            }
            self.verify_read(path, expected, &file, offset as u64 == len)?;
            Ok(offset)
        })();
        self.record_read(path, result)
    }

    fn record_read<R>(&self, path: &str, result: Result<R, ReadErrorKind>) -> Result<R, ReadError> {
        result.map_err(|kind| {
            let reason = match &kind {
                ReadErrorKind::SourceChanged => Some(RejectionReason::SourceChanged),
                ReadErrorKind::Tree(error) => {
                    Some(RejectionReason::Tree(TreeError::new(error.kind())))
                }
                ReadErrorKind::Consumer(_) => Some(RejectionReason::ReadFailed),
                ReadErrorKind::NotListedFile | ReadErrorKind::EmptyBuffer => None,
            };
            if let Some(reason) = reason {
                self.read_rejection
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert_with(|| Rejection {
                        path: path.into(),
                        reason,
                    });
            }
            ReadError {
                path: path.into(),
                kind,
            }
        })
    }

    fn open_parent(&self, path: &str) -> Result<(Option<T::Dir>, Snapshot, EntryName), TreeError> {
        self.check_root()?;
        let mut parent = None;
        let mut snapshot = self.root_snapshot;
        let name = if let Some((ancestors, name)) = path.rsplit_once('/') {
            let mut end = 0;
            for component in ancestors.split('/') {
                end += component.len();
                let expected = ancestors
                    .get(..end)
                    .and_then(|path| self.entry(path))
                    .ok_or_else(|| TreeError::new(ErrorKind::IdentityChanged))?;
                let dir = expected.snapshot.open_directory(
                    self.tree,
                    parent.as_ref().unwrap_or_else(|| self.tree.root()),
                    &EntryName::new(component)?,
                )?;
                parent = Some(dir);
                snapshot = expected.snapshot;
                end += 1;
            }
            name
        } else {
            path
        };
        Ok((parent, snapshot, EntryName::new(name)?))
    }

    fn read(
        &self,
        path: &str,
        buffer: &mut [u8],
        consume: &mut impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), ReadErrorKind> {
        let (expected, file) = self.open_listed_file(path, buffer.is_empty())?;
        let mut offset = 0;
        let len = expected.metadata().len;
        while offset < len {
            let remaining = usize::try_from(len - offset).unwrap_or(usize::MAX);
            let (request, _) = buffer.split_at_mut(buffer.len().min(remaining));
            let count = read_at(self.tree, &file, offset, request)?;
            let bytes = request
                .get(..count)
                .filter(|bytes| !bytes.is_empty())
                .ok_or(ReadErrorKind::SourceChanged)?;
            consume(bytes).map_err(ReadErrorKind::Consumer)?;
            offset += count as u64;
        }
        self.verify_read(path, expected, &file, true)
    }

    fn open_listed_file(
        &self,
        path: &str,
        empty_buffer: bool,
    ) -> Result<(Snapshot, T::File), ReadErrorKind> {
        let entry = self
            .entry(path)
            .filter(|entry| entry.kind == InputKind::File)
            .ok_or(ReadErrorKind::NotListedFile)?;
        if empty_buffer {
            return Err(ReadErrorKind::EmptyBuffer);
        }

        let expected = entry.snapshot;
        let (parent, _, name) = self.open_parent(path)?;
        let parent = parent.as_ref().unwrap_or_else(|| self.tree.root());
        Ok((expected, expected.open_file(self.tree, parent, &name)?))
    }

    fn verify_read(
        &self,
        path: &str,
        expected: Snapshot,
        file: &T::File,
        check_eof: bool,
    ) -> Result<(), ReadErrorKind> {
        if check_eof && read_at(self.tree, file, expected.metadata().len, &mut [0])? != 0 {
            return Err(ReadErrorKind::SourceChanged);
        }
        expected.check(self.tree.file_metadata(file)?)?;
        let (parent, _, name) = self.open_parent(path)?;
        let parent = parent.as_ref().unwrap_or_else(|| self.tree.root());
        expected.check(self.tree.entry_metadata(parent, &name)?)?;
        Ok(())
    }
}

pub(crate) fn read_at<T: Tree + ?Sized>(
    tree: &T,
    file: &T::File,
    offset: u64,
    buffer: &mut [u8],
) -> Result<usize, TreeError> {
    loop {
        match tree.read_at(file, offset, buffer) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// Failure while reading a root-relative input path.
#[derive(Debug)]
pub struct ReadError {
    pub path: String,
    pub kind: ReadErrorKind,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum ReadErrorKind {
    NotListedFile,
    EmptyBuffer,
    SourceChanged,
    Tree(TreeError),
    Consumer(io::Error),
}

impl From<TreeError> for ReadErrorKind {
    fn from(error: TreeError) -> Self {
        if source_changed(&error) {
            Self::SourceChanged
        } else {
            Self::Tree(error)
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}: ", self.path)?;
        match &self.kind {
            ReadErrorKind::NotListedFile => formatter.write_str("file not listed"),
            ReadErrorKind::EmptyBuffer => formatter.write_str("empty read buffer"),
            ReadErrorKind::SourceChanged => formatter.write_str("source changed"),
            ReadErrorKind::Tree(error) => fmt::Display::fmt(error, formatter),
            ReadErrorKind::Consumer(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ReadErrorKind::Tree(error) => Some(error),
            ReadErrorKind::Consumer(error) => Some(error),
            _ => None,
        }
    }
}
