// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::{HashMap, hash_map::Entry},
    env, fs,
    io::{self, Read},
    path::PathBuf,
    process,
    sync::{Arc, Mutex},
};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{
        EntryKind, EntryName, Metadata, ObjectId, RealTree, Tree, sync_directories,
        sync_file_and_parent, sync_move_parents,
    },
};

fn assert_kind<T>(result: Result<T, Error>, expected: ErrorKind) {
    assert_eq!(result.err().map(|error| error.kind()), Some(expected));
}

fn read_contents<T: Tree>(tree: &T, parent: &T::Dir, name: &EntryName) -> Result<Vec<u8>, Error> {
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

// These sequences take a Tree so they can be used with any backend that
// arranges the named fixtures and supplies the corresponding held parents.
fn lookup_outcomes<T: Tree>(tree: &T, readable: &T::Dir, restricted: &T::Dir) -> Result<(), Error> {
    let present = EntryName::new("present")?;
    let missing = EntryName::new("missing")?;
    let file = tree.open_file(readable, &present)?;
    let metadata = tree.file_metadata(&file)?;
    assert_eq!(metadata.kind, EntryKind::File);
    assert_eq!(tree.entry_metadata(readable, &present)?.id, metadata.id);
    assert_kind(tree.open_file(readable, &missing), ErrorKind::NotFound);
    assert_kind(
        tree.open_file(restricted, &present),
        ErrorKind::PermissionDenied,
    );
    assert_kind(
        tree.entry_metadata(restricted, &missing),
        ErrorKind::PermissionDenied,
    );
    Ok(())
}

fn preserve_occupied_target<T: Tree>(
    tree: &T,
    source_parent: &T::Dir,
    destination_parent: &T::Dir,
) -> Result<(), Error> {
    let name = EntryName::new("present")?;
    let (binding, source) = tree.bind_move_source(source_parent, &name)?;
    let destination = tree.entry_metadata(destination_parent, &name)?;
    let source_contents = read_contents(tree, source_parent, &name)?;
    let destination_contents = read_contents(tree, destination_parent, &name)?;
    assert_kind(
        tree.move_no_replace(&binding, destination_parent, &name),
        ErrorKind::AlreadyExists,
    );
    assert_eq!(tree.entry_metadata(source_parent, &name)?, source);
    assert_eq!(tree.entry_metadata(destination_parent, &name)?, destination);
    assert_eq!(read_contents(tree, source_parent, &name)?, source_contents);
    assert_eq!(
        read_contents(tree, destination_parent, &name)?,
        destination_contents,
    );
    Ok(())
}

fn move_to_empty_target<T: Tree>(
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

#[test]
fn entry_names_are_single_literal_components() -> Result<(), Error> {
    assert_eq!(EntryName::new("file")?.as_os_str(), "file");
    for bad in ["", ".", "..", "../a", "/a", "./a", "a/", "a\0"] {
        assert_kind(EntryName::new(bad), ErrorKind::InvalidInput);
    }
    #[cfg(windows)]
    for bad in [r"C:file", r"a\b", "file:stream", ".. "] {
        assert_kind(EntryName::new(bad), ErrorKind::InvalidInput);
    }
    Ok(())
}

#[test]
fn io_errors_keep_their_class_and_source() {
    for (io_kind, expected) in [
        (io::ErrorKind::NotFound, ErrorKind::NotFound),
        (io::ErrorKind::PermissionDenied, ErrorKind::PermissionDenied),
        (io::ErrorKind::AlreadyExists, ErrorKind::AlreadyExists),
        (io::ErrorKind::WouldBlock, ErrorKind::Busy),
        (io::ErrorKind::ResourceBusy, ErrorKind::Busy),
        (io::ErrorKind::StorageFull, ErrorKind::DiskFull),
        (io::ErrorKind::QuotaExceeded, ErrorKind::DiskFull),
        (io::ErrorKind::Unsupported, ErrorKind::NotAvailable),
        (io::ErrorKind::InvalidInput, ErrorKind::InvalidInput),
        (io::ErrorKind::NotADirectory, ErrorKind::NotADirectory),
        (io::ErrorKind::IsADirectory, ErrorKind::IsADirectory),
        (
            io::ErrorKind::DirectoryNotEmpty,
            ErrorKind::DirectoryNotEmpty,
        ),
        (io::ErrorKind::CrossesDevices, ErrorKind::CrossDevice),
        (io::ErrorKind::Interrupted, ErrorKind::Interrupted),
        (io::ErrorKind::Other, ErrorKind::Io),
    ] {
        let error = Error::from(io::Error::from(io_kind));
        assert_eq!(error.kind(), expected);
        let source =
            std::error::Error::source(&error).and_then(|source| source.downcast_ref::<io::Error>());
        assert_eq!(source.map(io::Error::kind), Some(io_kind));
    }
}

#[test]
fn lookups_distinguish_success_absence_and_denial() -> Result<(), Error> {
    let tree = TestTree::new(None)?;
    lookup_outcomes(&tree, tree.root(), &Dir::Restricted)
}

#[test]
fn an_occupied_move_target_is_preserved() -> Result<(), Error> {
    let tree = TestTree::new(None)?;
    preserve_occupied_target(&tree, tree.root(), &Dir::Destination)
}

#[test]
fn a_rebound_move_source_leaves_source_and_destination_untouched() -> Result<(), Error> {
    let tree = TestTree::new(None)?;
    let source_parent = tree.root();
    let destination_parent = &Dir::Destination;
    let name = EntryName::new("present")?;
    let destination = EntryName::new("missing")?;
    assert_kind(
        tree.entry_metadata(destination_parent, &destination),
        ErrorKind::NotFound,
    );
    let (binding, original) = tree.bind_move_source(source_parent, &name)?;
    let replacement = File {
        object: 3,
        bytes: b"replacement",
    };
    let _ = tree
        .entries
        .lock()
        .map_err(|_| Error::new(ErrorKind::Io))?
        .insert((*source_parent, name.clone()), replacement);
    let replacement_metadata = tree.file_metadata(&replacement)?;
    assert_ne!(replacement_metadata.id, original.id);

    assert_kind(
        tree.move_no_replace(&binding, destination_parent, &destination),
        ErrorKind::IdentityChanged,
    );
    assert_eq!(
        tree.entry_metadata(source_parent, &name)?,
        replacement_metadata,
    );
    assert_eq!(
        read_contents(&tree, source_parent, &name)?.as_slice(),
        replacement.bytes,
    );
    assert_kind(
        tree.entry_metadata(destination_parent, &destination),
        ErrorKind::NotFound,
    );
    Ok(())
}

#[test]
fn a_move_preserves_identity_and_confirms_both_parents() -> Result<(), Error> {
    let tree = TestTree::new(None)?;
    move_to_empty_target(&tree, tree.root(), &Dir::Destination)?;
    sync_move_parents(&tree, tree.root(), &Dir::Destination)?;
    tree.assert_barriers(&[Barrier::Dir(Dir::Destination), Barrier::Dir(Dir::Source)])
}

#[test]
fn a_failed_file_flush_leaves_the_step_unconfirmed() -> Result<(), Error> {
    let tree = TestTree::new(Some(Barrier::File(1)))?;
    let parent = tree.root();
    let file = tree.open_file_for_write(parent, &EntryName::new("present")?)?;
    assert_kind(sync_file_and_parent(&tree, &file, parent), ErrorKind::Io);
    tree.assert_barriers(&[Barrier::File(1)])
}

#[test]
fn a_failed_parent_flush_leaves_the_step_unconfirmed() -> Result<(), Error> {
    let tree = TestTree::new(Some(Barrier::Dir(Dir::Source)))?;
    let parent = tree.root();
    let file = tree.open_file_for_write(parent, &EntryName::new("present")?)?;
    assert_kind(sync_file_and_parent(&tree, &file, parent), ErrorKind::Io);
    tree.assert_barriers(&[Barrier::File(1), Barrier::Dir(Dir::Source)])
}

#[test]
fn new_directory_barriers_stop_at_the_failed_ancestor() -> Result<(), Error> {
    let tree = TestTree::new(Some(Barrier::Dir(Dir::Destination)))?;
    assert_kind(
        sync_directories(&tree, &[&Dir::Child, &Dir::Destination, tree.root()]),
        ErrorKind::Io,
    );
    tree.assert_barriers(&[Barrier::Dir(Dir::Child), Barrier::Dir(Dir::Destination)])
}

#[test]
fn a_failed_move_parent_flush_can_be_retried_without_moving_again() -> Result<(), Error> {
    let tree = TestTree::new(Some(Barrier::Dir(Dir::Source)))?;
    move_to_empty_target(&tree, tree.root(), &Dir::Destination)?;
    assert_kind(
        sync_move_parents(&tree, tree.root(), &Dir::Destination),
        ErrorKind::Io,
    );
    let destination = EntryName::new("missing")?;
    let moved = tree.entry_metadata(&Dir::Destination, &destination)?;
    sync_move_parents(&tree, tree.root(), &Dir::Destination)?;
    assert_eq!(tree.entry_metadata(&Dir::Destination, &destination)?, moved);
    tree.assert_barriers(&[
        Barrier::Dir(Dir::Destination),
        Barrier::Dir(Dir::Source),
        Barrier::Dir(Dir::Destination),
        Barrier::Dir(Dir::Source),
    ])
}

#[test]
fn native_connection_is_unavailable_without_creating_entries() -> io::Result<()> {
    let root = TestRoot::new()?;
    assert_kind(RealTree::open(&root.0), ErrorKind::NotAvailable);
    assert_kind(
        RealTree::open(&root.0.join("missing")),
        ErrorKind::NotAvailable,
    );
    assert!(fs::read_dir(&root.0)?.next().transpose()?.is_none());
    Ok(())
}

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> io::Result<Self> {
        for attempt in 0..100 {
            let path = env::temp_dir().join(format!("impluvium-tree-{}-{attempt}", process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Dir {
    Source,
    Destination,
    Child,
    Restricted,
}

#[derive(Clone, Copy)]
struct File {
    object: u128,
    bytes: &'static [u8],
}

type Namespace = Arc<Mutex<HashMap<(Dir, EntryName), File>>>;

struct MoveSource {
    entries: Namespace,
    key: (Dir, EntryName),
    file: File,
}

struct Writable(File);

impl AsRef<File> for Writable {
    fn as_ref(&self) -> &File {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Barrier {
    File(u128),
    Dir(Dir),
}

#[derive(Default)]
struct BarrierLog {
    calls: Vec<Barrier>,
    fail_once: Option<Barrier>,
}

// A small fixture for lookups, moves and barrier ordering.
struct TestTree {
    entries: Namespace,
    barriers: Mutex<BarrierLog>,
}

impl TestTree {
    fn new(fail_once: Option<Barrier>) -> Result<Self, Error> {
        let name = EntryName::new("present")?;
        let entries = HashMap::from([
            (
                (Dir::Source, name.clone()),
                File {
                    object: 1,
                    bytes: b"source",
                },
            ),
            (
                (Dir::Destination, name),
                File {
                    object: 2,
                    bytes: b"destination",
                },
            ),
        ]);
        Ok(Self {
            entries: Arc::new(Mutex::new(entries)),
            barriers: Mutex::new(BarrierLog {
                fail_once,
                ..BarrierLog::default()
            }),
        })
    }

    fn barrier(&self, barrier: Barrier) -> Result<(), Error> {
        let mut log = self
            .barriers
            .lock()
            .map_err(|_| Error::new(ErrorKind::Io))?;
        log.calls.push(barrier);
        if log.fail_once == Some(barrier) {
            log.fail_once = None;
            return Err(Error::new(ErrorKind::Io));
        }
        Ok(())
    }

    fn assert_barriers(&self, expected: &[Barrier]) -> Result<(), Error> {
        let log = self
            .barriers
            .lock()
            .map_err(|_| Error::new(ErrorKind::Io))?;
        assert_eq!(log.calls.as_slice(), expected);
        Ok(())
    }
}

impl Tree for TestTree {
    type Dir = Dir;
    type File = File;
    type WriteFile = Writable;
    type Entries = std::iter::Empty<Result<EntryName, Error>>;
    type MoveSource = MoveSource;

    fn root(&self) -> &Self::Dir {
        &Dir::Source
    }

    fn open_dir(&self, _parent: &Dir, _name: &EntryName) -> Result<Dir, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn create_dir(&self, _parent: &Dir, _name: &EntryName) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn read_dir(&self, _dir: &Dir) -> Result<Self::Entries, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn dir_id(&self, _dir: &Dir) -> Result<ObjectId, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn entry_metadata(&self, parent: &Dir, name: &EntryName) -> Result<Metadata, Error> {
        self.file_metadata(&self.open_file(parent, name)?)
    }

    fn read_link(&self, _parent: &Dir, _name: &EntryName) -> Result<PathBuf, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn open_file(&self, parent: &Dir, name: &EntryName) -> Result<File, Error> {
        if *parent == Dir::Restricted {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        let entries = self.entries.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        entries
            .get(&(*parent, name.clone()))
            .copied()
            .ok_or_else(|| Error::new(ErrorKind::NotFound))
    }

    fn open_file_for_write(&self, parent: &Dir, name: &EntryName) -> Result<Writable, Error> {
        self.open_file(parent, name).map(Writable)
    }

    fn create_file(&self, _parent: &Dir, _name: &EntryName) -> Result<Writable, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn file_metadata(&self, file: &File) -> Result<Metadata, Error> {
        Ok(Metadata {
            id: ObjectId {
                volume: 1,
                object: file.object,
            },
            kind: EntryKind::File,
            len: file.bytes.len() as u64,
            unix_mode: None,
        })
    }

    fn read_at(&self, file: &File, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        let Ok(offset) = usize::try_from(offset) else {
            return Ok(0);
        };
        let mut bytes = file.bytes.get(offset..).unwrap_or_default();
        bytes.read(buffer).map_err(Error::from)
    }

    fn write_at(&self, _file: &Writable, _offset: u64, _data: &[u8]) -> Result<usize, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn set_len(&self, _file: &Writable, _len: u64) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn set_unix_mode(&self, _file: &Writable, _mode: u32) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn sync_file(&self, file: &Writable) -> Result<(), Error> {
        self.barrier(Barrier::File(file.as_ref().object))
    }

    fn sync_dir(&self, dir: &Dir) -> Result<(), Error> {
        self.barrier(Barrier::Dir(*dir))
    }

    fn bind_move_source(
        &self,
        parent: &Dir,
        name: &EntryName,
    ) -> Result<(MoveSource, Metadata), Error> {
        let file = self.open_file(parent, name)?;
        let metadata = self.file_metadata(&file)?;
        let binding = MoveSource {
            entries: Arc::clone(&self.entries),
            key: (*parent, name.clone()),
            file,
        };
        Ok((binding, metadata))
    }

    fn move_no_replace(
        &self,
        source: &MoveSource,
        destination_parent: &Dir,
        destination: &EntryName,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.entries, &source.entries) {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        if *destination_parent == Dir::Restricted {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        let mut entries = self.entries.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        // Keep the namespace locked across the identity check and the move.
        let file = entries
            .get(&source.key)
            .copied()
            .filter(|file| file.object == source.file.object)
            .ok_or_else(|| Error::new(ErrorKind::IdentityChanged))?;
        let Entry::Vacant(target) = entries.entry((*destination_parent, destination.clone()))
        else {
            return Err(Error::new(ErrorKind::AlreadyExists));
        };
        target.insert(file);
        let _ = entries.remove(&source.key);
        Ok(())
    }

    fn remove_file(&self, _parent: &Dir, _name: &EntryName) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn remove_dir(&self, _parent: &Dir, _name: &EntryName) -> Result<(), Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }

    fn free_space(&self, _dir: &Dir) -> Result<u64, Error> {
        Err(Error::new(ErrorKind::NotAvailable))
    }
}
