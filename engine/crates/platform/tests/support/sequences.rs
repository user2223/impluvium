// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryKind, EntryName, Tree, sync_directories, sync_file_and_parent, sync_move_parents},
};

pub fn assert_kind<T>(result: Result<T, Error>, expected: ErrorKind) {
    assert_eq!(result.err().map(|error| error.kind()), Some(expected));
}

pub fn read_contents<T: Tree>(
    tree: &T,
    parent: &T::Dir,
    name: &EntryName,
) -> Result<Vec<u8>, Error> {
    let file = tree.open_file(parent, name)?;
    let mut contents = Vec::new();
    let mut buffer = [0; 4];
    loop {
        let count = tree.read_at(&file, contents.len() as u64, &mut buffer)?;
        if count == 0 {
            return Ok(contents);
        }
        let bytes = buffer
            .get(..count)
            .ok_or_else(|| Error::new(ErrorKind::Io))?;
        contents.extend_from_slice(bytes);
    }
}

pub fn readable_lookup_outcomes<T: Tree>(tree: &T, readable: &T::Dir) -> Result<(), Error> {
    let present = EntryName::new("present")?;
    let missing = EntryName::new("missing")?;
    let file = tree.open_file(readable, &present)?;
    let metadata = tree.file_metadata(&file)?;
    assert_eq!(metadata.kind, EntryKind::File);
    assert_eq!(tree.entry_metadata(readable, &present)?.id, metadata.id);
    assert_kind(tree.open_file(readable, &missing), ErrorKind::NotFound);
    Ok(())
}

pub fn preserve_occupied_target<T: Tree>(
    tree: &T,
    source_parent: &T::Dir,
    destination_parent: &T::Dir,
) -> Result<(), Error> {
    assert!(occupied_target_is_preserved(
        tree,
        source_parent,
        destination_parent,
        |binding, parent, name| tree.move_no_replace(binding, parent, name),
    )?);
    Ok(())
}

pub fn occupied_target_is_preserved<T: Tree>(
    tree: &T,
    source_parent: &T::Dir,
    destination_parent: &T::Dir,
    move_entry: impl FnOnce(&T::MoveSource, &T::Dir, &EntryName) -> Result<(), Error>,
) -> Result<bool, Error> {
    let name = EntryName::new("present")?;
    let (binding, source) = tree.bind_move_source(source_parent, &name)?;
    let destination = tree.entry_metadata(destination_parent, &name)?;
    let source_contents = read_contents(tree, source_parent, &name)?;
    let destination_contents = read_contents(tree, destination_parent, &name)?;
    let result = move_entry(&binding, destination_parent, &name);
    let metadata = (
        tree.entry_metadata(source_parent, &name).ok(),
        tree.entry_metadata(destination_parent, &name).ok(),
    );
    let contents = (
        read_contents(tree, source_parent, &name).ok(),
        read_contents(tree, destination_parent, &name).ok(),
    );
    Ok(
        result.is_err_and(|error| error.kind() == ErrorKind::AlreadyExists)
            && metadata == (Some(source), Some(destination))
            && contents == (Some(source_contents), Some(destination_contents)),
    )
}

pub fn move_to_empty_target<T: Tree>(
    tree: &T,
    source_parent: &T::Dir,
    destination_parent: &T::Dir,
) -> Result<(), Error> {
    let source = EntryName::new("present")?;
    let destination = EntryName::new("missing")?;
    let handle = tree.open_file(source_parent, &source)?;
    let original = tree.file_metadata(&handle)?;
    let (binding, bound) = tree.bind_move_source(source_parent, &source)?;
    assert_eq!(bound.id, original.id);
    tree.move_no_replace(&binding, destination_parent, &destination)?;
    assert_kind(
        tree.entry_metadata(source_parent, &source),
        ErrorKind::NotFound,
    );
    assert_eq!(
        tree.entry_metadata(destination_parent, &destination)?.id,
        original.id,
    );
    assert_eq!(tree.file_metadata(&handle)?, original);
    Ok(())
}

pub fn positioned_io_and_directory_barriers<T: Tree>(tree: &T) -> Result<(), Error> {
    let parent = tree.root();
    let outer = EntryName::new("outer")?;
    let inner = EntryName::new("inner")?;
    let name = EntryName::new("data")?;
    tree.create_dir(parent, &outer)?;
    assert_kind(tree.create_dir(parent, &outer), ErrorKind::AlreadyExists);
    let outer_dir = tree.open_dir(parent, &outer)?;
    tree.create_dir(&outer_dir, &inner)?;
    let inner_dir = tree.open_dir(&outer_dir, &inner)?;
    let directory_metadata = tree.dir_metadata(&inner_dir)?;
    assert!(tree.dir_metadata(parent)?.modified_ns.is_some());
    assert!(directory_metadata.modified_ns.is_some());
    assert_eq!(directory_metadata, tree.entry_metadata(&outer_dir, &inner)?);
    assert_eq!(tree.dir_id(&inner_dir)?, directory_metadata.id);
    sync_directories(tree, &[&inner_dir, &outer_dir, parent])?;

    let file = tree.create_file(&inner_dir, &name)?;
    assert_eq!(tree.write_at(&file, 3, b"xy")?, 2);
    assert_eq!(tree.write_at(&file, 1, b"z")?, 1);
    tree.set_len(&file, 4)?;
    tree.set_unix_mode(&file, 0o640)?;
    let file_metadata = tree.file_metadata(file.as_ref())?;
    assert!(file_metadata.modified_ns.is_some());
    assert_eq!(file_metadata, tree.entry_metadata(&inner_dir, &name)?);
    assert_eq!(file_metadata.unix_mode, Some(0o640));
    assert_eq!(file_metadata.len, 4);
    sync_file_and_parent(tree, &file, &inner_dir)?;

    assert_kind(
        tree.create_file(&inner_dir, &name),
        ErrorKind::AlreadyExists,
    );
    assert_kind(
        tree.remove_dir(&outer_dir, &inner),
        ErrorKind::DirectoryNotEmpty,
    );
    assert_kind(
        tree.remove_file(&outer_dir, &inner),
        ErrorKind::IsADirectory,
    );
    let existing = tree.open_file_for_write(&inner_dir, &name)?;
    assert_eq!(
        tree.file_metadata(existing.as_ref())?,
        tree.file_metadata(file.as_ref())?
    );
    assert_eq!(
        read_contents(tree, &inner_dir, &name)?.as_slice(),
        b"\0z\0x"
    );
    let entries = tree.read_dir(&inner_dir)?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(entries.as_slice(), std::slice::from_ref(&name));
    tree.remove_file(&inner_dir, &name)?;
    tree.sync_dir(&inner_dir)?;
    tree.remove_dir(&outer_dir, &inner)?;
    tree.sync_dir(&outer_dir)?;
    Ok(())
}

#[derive(Clone, Copy)]
pub struct MarkerBarriers {
    pub file: bool,
    pub source: bool,
    pub destination: bool,
}

impl MarkerBarriers {
    pub const ALL: Self = Self {
        file: true,
        source: true,
        destination: true,
    };
}

const MARKER: &[u8] = b"ready\n";
const MARKER_MODE: u32 = 0o640;

pub fn publish_marker<T: Tree>(tree: &T, barriers: MarkerBarriers) -> Result<(), Error> {
    let root = tree.root();
    let pending = EntryName::new("pending")?;
    let published = EntryName::new("published")?;
    let marker = EntryName::new("marker")?;
    tree.create_dir(root, &pending)?;
    tree.create_dir(root, &published)?;
    let source = tree.open_dir(root, &pending)?;
    let target = tree.open_dir(root, &published)?;
    sync_directories(tree, &[&source, &target, root])?;

    let file = tree.create_file(&source, &marker)?;
    assert_eq!(tree.write_at(&file, 0, b"pending")?, 7);
    assert_eq!(tree.write_at(&file, 0, MARKER)?, MARKER.len());
    tree.set_len(&file, MARKER.len() as u64)?;
    tree.set_unix_mode(&file, MARKER_MODE)?;
    if barriers.file {
        tree.sync_file(&file)?;
    }
    tree.sync_dir(&source)?;

    let (binding, _) = tree.bind_move_source(&source, &marker)?;
    tree.move_no_replace(&binding, &target, &marker)?;
    match (barriers.source, barriers.destination) {
        (true, true) => sync_move_parents(tree, &source, &target)?,
        (true, false) => tree.sync_dir(&source)?,
        (false, true) => tree.sync_dir(&target)?,
        (false, false) => {}
    }
    Ok(())
}

pub fn marker_is_published<T: Tree>(tree: &T) -> Result<bool, Error> {
    let source = tree.open_dir(tree.root(), &EntryName::new("pending")?)?;
    let target = tree.open_dir(tree.root(), &EntryName::new("published")?)?;
    let name = EntryName::new("marker")?;
    let source_absent = tree
        .entry_metadata(&source, &name)
        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
    let metadata = match tree.entry_metadata(&target, &name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(source_absent
        && metadata.unix_mode == Some(MARKER_MODE)
        && read_contents(tree, &target, &name)?.as_slice() == MARKER)
}
