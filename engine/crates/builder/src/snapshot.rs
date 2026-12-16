// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::path::PathBuf;

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryName, Metadata, Tree},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Snapshot(Metadata);

impl Snapshot {
    pub(crate) fn capture(metadata: Metadata) -> Result<Self, Error> {
        if metadata.modified_ns.is_none() {
            return Err(Error::new(ErrorKind::NotAvailable));
        }
        Ok(Self(metadata))
    }

    pub(crate) fn metadata(self) -> Metadata {
        self.0
    }

    pub(crate) fn check(self, observed: Metadata) -> Result<(), Error> {
        if self != Self::capture(observed)? {
            return Err(Error::new(ErrorKind::IdentityChanged));
        }
        Ok(())
    }

    pub(crate) fn open_directory<T: Tree + ?Sized>(
        self,
        tree: &T,
        parent: &T::Dir,
        name: &EntryName,
    ) -> Result<T::Dir, Error> {
        let directory = tree.open_dir(parent, name)?;
        self.check(tree.dir_metadata(&directory)?)?;
        self.check(tree.entry_metadata(parent, name)?)?;
        Ok(directory)
    }

    pub(crate) fn open_file<T: Tree + ?Sized>(
        self,
        tree: &T,
        parent: &T::Dir,
        name: &EntryName,
    ) -> Result<T::File, Error> {
        self.check(tree.entry_metadata(parent, name)?)?;
        let file = tree.open_file(parent, name)?;
        self.check(tree.file_metadata(&file)?)?;
        Ok(file)
    }

    pub(crate) fn read_link<T: Tree + ?Sized>(
        self,
        tree: &T,
        parent: &T::Dir,
        parent_snapshot: Self,
        name: &EntryName,
    ) -> Result<PathBuf, Error> {
        self.check(tree.entry_metadata(parent, name)?)?;
        parent_snapshot.check(tree.dir_metadata(parent)?)?;
        let target = tree.read_link(parent, name);
        self.check(tree.entry_metadata(parent, name)?)?;
        parent_snapshot.check(tree.dir_metadata(parent)?)?;
        target
    }
}

pub(crate) fn source_changed(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::IdentityChanged
            | ErrorKind::NotFound
            | ErrorKind::NotADirectory
            | ErrorKind::IsADirectory
    )
}
