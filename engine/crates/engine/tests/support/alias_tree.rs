// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::path::PathBuf;

use impluvium_platform::{
    error::Error,
    linux::RealTree,
    tree::{EntryName, Metadata, ObjectId, Tree},
};

use crate::state::library::LibraryTree;

pub(super) const LISTED_TARGET: &str = "Caf\u{e9}";
pub(super) const LOOKUP_TARGET: &str = "Cafe\u{301}";

/// A root with two lookup spellings for one directory entry.
pub(super) struct AliasTree<'a>(pub(super) &'a RealTree);

impl AliasTree<'_> {
    fn lookup(&self, parent: &<Self as Tree>::Dir, name: &EntryName) -> Result<EntryName, Error> {
        if std::ptr::eq(parent, self.root()) && name.as_os_str() == LOOKUP_TARGET {
            EntryName::new(LISTED_TARGET)
        } else {
            Ok(name.clone())
        }
    }
}

impl Tree for AliasTree<'_> {
    type Dir = <RealTree as Tree>::Dir;
    type File = <RealTree as Tree>::File;
    type WriteFile = <RealTree as Tree>::WriteFile;
    type Entries = <RealTree as Tree>::Entries;
    type MoveSource = <RealTree as Tree>::MoveSource;

    fn root(&self) -> &Self::Dir {
        self.0.root()
    }

    fn open_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::Dir, Error> {
        self.0.open_dir(parent, &self.lookup(parent, name)?)
    }

    fn create_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.0.create_dir(parent, name)
    }

    fn read_dir(&self, dir: &Self::Dir) -> Result<Self::Entries, Error> {
        self.0.read_dir(dir)
    }

    fn dir_id(&self, dir: &Self::Dir) -> Result<ObjectId, Error> {
        self.0.dir_id(dir)
    }

    fn dir_metadata(&self, dir: &Self::Dir) -> Result<Metadata, Error> {
        self.0.dir_metadata(dir)
    }

    fn entry_metadata(&self, parent: &Self::Dir, name: &EntryName) -> Result<Metadata, Error> {
        self.0.entry_metadata(parent, &self.lookup(parent, name)?)
    }

    fn read_link(&self, parent: &Self::Dir, name: &EntryName) -> Result<PathBuf, Error> {
        self.0.read_link(parent, name)
    }

    fn open_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::File, Error> {
        self.0.open_file(parent, name)
    }

    fn open_file_for_write(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<Self::WriteFile, Error> {
        self.0.open_file_for_write(parent, name)
    }

    fn create_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<Self::WriteFile, Error> {
        self.0.create_file(parent, name)
    }

    fn file_metadata(&self, file: &Self::File) -> Result<Metadata, Error> {
        self.0.file_metadata(file)
    }

    fn read_at(&self, file: &Self::File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        self.0.read_at(file, offset, buffer)
    }

    fn write_at(&self, file: &Self::WriteFile, offset: u64, data: &[u8]) -> Result<usize, Error> {
        self.0.write_at(file, offset, data)
    }

    fn set_len(&self, file: &Self::WriteFile, len: u64) -> Result<(), Error> {
        self.0.set_len(file, len)
    }

    fn set_unix_mode(&self, file: &Self::WriteFile, mode: u32) -> Result<(), Error> {
        self.0.set_unix_mode(file, mode)
    }

    fn sync_file(&self, file: &Self::WriteFile) -> Result<(), Error> {
        self.0.sync_file(file)
    }

    fn sync_dir(&self, dir: &Self::Dir) -> Result<(), Error> {
        self.0.sync_dir(dir)
    }

    fn bind_move_source(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
    ) -> Result<(Self::MoveSource, Metadata), Error> {
        self.0.bind_move_source(parent, &self.lookup(parent, name)?)
    }

    fn move_no_replace(
        &self,
        source: &Self::MoveSource,
        destination_parent: &Self::Dir,
        destination: &EntryName,
    ) -> Result<(), Error> {
        self.0
            .move_no_replace(source, destination_parent, destination)
    }

    fn replace_file(
        &self,
        parent: &Self::Dir,
        source: &EntryName,
        staged: &Self::File,
        destination: &EntryName,
        previous: Option<&Self::File>,
    ) -> Result<(), Error> {
        self.0
            .replace_file(parent, source, staged, destination, previous)
    }

    fn remove_file(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.0.remove_file(parent, name)
    }

    fn remove_file_checked(
        &self,
        parent: &Self::Dir,
        name: &EntryName,
        file: &Self::File,
    ) -> Result<(), Error> {
        self.0.remove_file_checked(parent, name, file)
    }

    fn remove_dir(&self, parent: &Self::Dir, name: &EntryName) -> Result<(), Error> {
        self.0.remove_dir(parent, name)
    }

    fn free_space(&self, dir: &Self::Dir) -> Result<u64, Error> {
        self.0.free_space(dir)
    }
}

impl LibraryTree for AliasTree<'_> {
    fn open_game_control(&self, game: &Self::Dir) -> Result<Self::Dir, Error> {
        self.0.open_game_control(game)
    }
}
