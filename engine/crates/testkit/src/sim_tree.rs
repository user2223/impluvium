// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! In-memory tree with held object identities and a durability log.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryKind, EntryName, Metadata, ObjectId, Tree},
};

pub(crate) type Id = u128;
pub(crate) type DirectoryEntries = BTreeMap<OsString, Id>;
pub(crate) const ROOT: Id = 0;
const DEFAULT_CAPACITY: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct SimDir(Handle);

#[derive(Clone, Debug)]
pub struct SimFile(Handle);

#[derive(Debug)]
pub struct SimWriteFile(SimFile);

impl AsRef<SimFile> for SimWriteFile {
    fn as_ref(&self) -> &SimFile {
        &self.0
    }
}

#[derive(Debug)]
pub struct SimMoveSource {
    parent: SimDir,
    name: EntryName,
    id: Id,
}

#[derive(Clone, Debug)]
struct Handle {
    owner: Arc<()>,
    id: Id,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Slot {
    pub(crate) parent: Id,
    pub(crate) name: OsString,
}

impl Slot {
    fn new(parent: Id, name: &EntryName) -> Self {
        Self {
            parent,
            name: name.as_os_str().to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum NameChange {
    Insert(Slot, Id),
    Remove(Slot, Id),
    Move { from: Slot, to: Slot, id: Id },
}

impl NameChange {
    pub(crate) fn id(&self) -> Id {
        match self {
            Self::Insert(_, id) | Self::Remove(_, id) | Self::Move { id, .. } => *id,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Names {
    pub(crate) entries: BTreeMap<Id, DirectoryEntries>,
    locations: BTreeMap<Id, Slot>,
}

impl Names {
    fn get(&self, slot: &Slot) -> Option<Id> {
        self.entries.get(&slot.parent)?.get(&slot.name).copied()
    }

    fn linked(&self, id: Id) -> bool {
        id == ROOT || self.locations.contains_key(&id)
    }

    fn contains_ancestor(&self, mut parent: Id, ancestor: Id) -> bool {
        while parent != ancestor {
            let Some(slot) = self.locations.get(&parent) else {
                return false;
            };
            parent = slot.parent;
        }
        true
    }

    fn insert(&mut self, slot: &Slot, id: Id) {
        self.entries
            .entry(slot.parent)
            .or_default()
            .insert(slot.name.clone(), id);
        self.locations.insert(id, slot.clone());
    }

    fn remove(&mut self, slot: &Slot, id: Id) {
        if let Some(entries) = self.entries.get_mut(&slot.parent) {
            entries.remove(&slot.name);
        }
        self.locations.remove(&id);
    }

    fn detach(&mut self, id: Id) {
        if let Some(slot) = self.locations.get(&id).cloned() {
            self.remove(&slot, id);
        }
    }

    /// Confirm the observed names and reconcile the other sides of their moves.
    pub(crate) fn confirm_directory(
        &mut self,
        dir: Id,
        entries: &DirectoryEntries,
        live: &Self,
        objects: &BTreeMap<Id, Object>,
    ) -> BTreeSet<Id> {
        let mut confirmed = BTreeSet::new();
        let mut pending = Vec::new();
        if let Some(previous) = self.entries.get(&dir).cloned() {
            for (name, id) in previous {
                if entries.get(&name) != Some(&id) {
                    self.remove(&Slot { parent: dir, name }, id);
                    // A directory that left this parent by rename must have
                    // moved to its new location as part of the same step.
                    if matches!(objects.get(&id), Some(Object::Directory)) {
                        pending.push(id);
                    }
                }
            }
        }
        pending.extend(entries.values().copied());

        while let Some(id) = pending.pop() {
            if !confirmed.insert(id) {
                continue;
            }
            let target = live.locations.get(&id);
            if self.locations.get(&id) == target {
                continue;
            }
            self.detach(id);
            let Some(target) = target else {
                continue;
            };
            if let Some(displaced) = self.get(target) {
                self.remove(target, displaced);
                if matches!(objects.get(&displaced), Some(Object::Directory)) {
                    pending.push(displaced);
                }
            }
            if let Some(stale) = self.stale_cycle_link(target.parent, id, live) {
                self.detach(stale);
                pending.push(stale);
            }
            self.insert(target, id);
        }
        confirmed
    }

    fn stale_cycle_link(&self, mut parent: Id, id: Id, live: &Self) -> Option<Id> {
        let mut stale = None;
        while parent != id {
            let slot = self.locations.get(&parent)?;
            // The live tree admits the new link, so any path back to the
            // moved directory contains a placement superseded by a rename.
            if live.locations.get(&parent) != Some(slot) {
                stale = Some(parent);
            }
            parent = slot.parent;
        }
        stale
    }

    /// Replay a name change if its affected slots permit it.
    pub(crate) fn apply(&mut self, change: &NameChange) -> bool {
        match change {
            NameChange::Insert(slot, id)
                if self.get(slot).is_none()
                    && !self.linked(*id)
                    && !self.contains_ancestor(slot.parent, *id) =>
            {
                self.insert(slot, *id);
            }
            NameChange::Remove(slot, id) if self.get(slot) == Some(*id) => {
                self.remove(slot, *id);
            }
            NameChange::Move { from, to, id }
                if self.get(from) == Some(*id)
                    && self.get(to).is_none()
                    && !self.contains_ancestor(to.parent, *id) =>
            {
                self.remove(from, *id);
                self.insert(to, *id);
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn retain(&mut self, mut retained: impl FnMut(&Id) -> bool) {
        self.entries.retain(|id, _| retained(id));
        self.locations.retain(|id, _| retained(id));
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileData {
    pub(crate) bytes: Vec<u8>,
    mode: u32,
}

impl FileData {
    pub(crate) fn resize(&mut self, len: u64, limit: u64) -> Result<(), Error> {
        if len > limit {
            return Err(Error::new(ErrorKind::DiskFull));
        }
        let len = usize::try_from(len).map_err(|_| Error::new(ErrorKind::DiskFull))?;
        self.bytes
            .try_reserve_exact(len.saturating_sub(self.bytes.len()))
            .map_err(|_| Error::new(ErrorKind::DiskFull))?;
        self.bytes.resize(len, 0);
        Ok(())
    }

    pub(crate) fn write(&mut self, offset: u64, data: &[u8], limit: u64) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        if end > self.bytes.len() as u64 {
            self.resize(end, limit)?;
        }
        let offset = usize::try_from(offset).map_err(|_| Error::new(ErrorKind::DiskFull))?;
        let target = self
            .bytes
            .get_mut(offset..offset + data.len())
            .ok_or_else(|| Error::new(ErrorKind::Io))?;
        target.copy_from_slice(data);
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Object {
    Directory,
    File(FileData),
    Symlink(PathBuf),
}

impl Object {
    pub(crate) fn metadata(&self, id: Id, modified_ns: i128) -> Metadata {
        let (kind, len, unix_mode) = match self {
            Self::Directory => (EntryKind::Directory, 0, Some(0o700)),
            Self::File(file) => (EntryKind::File, file.bytes.len() as u64, Some(file.mode)),
            Self::Symlink(target) => (
                EntryKind::Symlink,
                target.as_os_str().as_encoded_bytes().len() as u64,
                Some(0o777),
            ),
        };
        Metadata {
            id: object_id(id),
            kind,
            len,
            modified_ns: Some(modified_ns),
            unix_mode,
        }
    }

    fn len(&self) -> u64 {
        match self {
            Self::File(file) => file.bytes.len() as u64,
            _ => 0,
        }
    }

    fn as_file(&self) -> Result<&FileData, Error> {
        match self {
            Self::File(file) => Ok(file),
            Self::Directory => Err(Error::new(ErrorKind::IsADirectory)),
            Self::Symlink(_) => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }
}

fn object_id(id: Id) -> ObjectId {
    ObjectId {
        volume: 1,
        object: id,
    }
}

#[derive(Clone, Debug)]
pub(crate) enum FileChange {
    Write { offset: u64, data: Vec<u8> },
    Resize(u64),
    Mode(u32),
}

impl FileChange {
    pub(crate) fn apply(&self, file: &mut FileData, limit: u64) -> Result<(), Error> {
        match self {
            Self::Write { offset, data } => file.write(*offset, data, limit),
            Self::Resize(len) => file.resize(*len, limit),
            Self::Mode(mode) if *mode & !0o777 == 0 => {
                file.mode = *mode;
                Ok(())
            }
            Self::Mode(_) => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Operation {
    Create {
        slot: Slot,
        id: Id,
        object: Object,
    },
    Name(NameChange),
    File(Id, FileChange),
    SyncFile(Id),
    SyncDir {
        id: Id,
        entries: DirectoryEntries,
    },
    Rejected(&'static str, ErrorKind),
    Injected {
        description: String,
        effect: Option<Box<Operation>>,
    },
}

impl Operation {
    pub(crate) fn effect(&self) -> Option<&Self> {
        let mut operation = self;
        while let Self::Injected { effect, .. } = operation {
            operation = effect.as_deref()?;
        }
        Some(operation)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Image {
    pub(crate) names: Names,
    pub(crate) objects: BTreeMap<Id, Object>,
    pub(crate) capacity: u64,
    modified_ns: BTreeMap<Id, i128>,
}

impl Image {
    fn object(&self, id: Id) -> Result<&Object, Error> {
        self.objects
            .get(&id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound))
    }

    pub(crate) fn modified_ns(&self, id: Id) -> i128 {
        self.modified_ns.get(&id).copied().unwrap_or_default()
    }

    fn metadata(&self, id: Id) -> Result<Metadata, Error> {
        Ok(self.object(id)?.metadata(id, self.modified_ns(id)))
    }

    fn lookup(&self, slot: &Slot) -> Result<Id, Error> {
        self.names
            .get(slot)
            .ok_or_else(|| Error::new(ErrorKind::NotFound))
    }

    fn used(&self) -> u64 {
        self.objects
            .iter()
            .filter(|(id, _)| self.names.linked(**id))
            .fold(0_u64, |used, (_, object)| used.saturating_add(object.len()))
    }

    fn free(&self) -> u64 {
        self.capacity.saturating_sub(self.used())
    }

    pub(crate) fn file_mut(&mut self, id: Id) -> Result<&mut FileData, Error> {
        match self.objects.get_mut(&id) {
            Some(Object::File(file)) => Ok(file),
            _ => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }
}

struct State {
    initial: Image,
    live: Image,
    operations: Vec<Operation>,
    next_id: Id,
}

impl State {
    fn update_modified_times(&mut self, operation: &Operation) {
        // The log advances under the same lock as the live mutation. Objects
        // changed by a single operation share its timestamp.
        let timestamp = self.operations.len() as i128 + 1;
        let mut touch = |id| {
            self.live.modified_ns.insert(id, timestamp);
        };
        match operation {
            Operation::Create { slot, id, .. } => {
                touch(slot.parent);
                touch(*id);
            }
            Operation::Name(NameChange::Remove(slot, _)) => touch(slot.parent),
            Operation::Name(NameChange::Move { from, to, .. }) => {
                touch(from.parent);
                touch(to.parent);
            }
            Operation::File(id, FileChange::Resize(_)) => touch(*id),
            Operation::File(id, FileChange::Write { data, .. }) if !data.is_empty() => touch(*id),
            _ => {}
        }
    }
}

/// A case-sensitive tree. File contents, metadata and namespace mutations are
/// immediately visible. Use the crash module to reconstruct a durable image.
///
/// The capacity limits the logical bytes of linked files. Unlinked file handles
/// remain usable, with each unlinked file individually bounded by the capacity.
pub struct SimTree {
    root: SimDir,
    state: Mutex<State>,
}

impl Default for SimTree {
    fn default() -> Self {
        Self::new()
    }
}

impl SimTree {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    pub fn with_capacity(capacity: u64) -> Self {
        Self::from_image(Image {
            names: Names::default(),
            objects: BTreeMap::from([(ROOT, Object::Directory)]),
            capacity,
            modified_ns: BTreeMap::new(),
        })
    }

    pub(crate) fn from_image(image: Image) -> Self {
        let next_id = image
            .objects
            .last_key_value()
            .map_or(1, |(id, _)| id.saturating_add(1));
        Self {
            root: SimDir(Handle {
                owner: Arc::new(()),
                id: ROOT,
            }),
            state: Mutex::new(State {
                initial: image.clone(),
                live: image,
                operations: Vec::new(),
                next_id,
            }),
        }
    }

    /// Create a link fixture. Tree callers can observe, move and unlink it.
    pub fn create_symlink(
        &self,
        parent: &SimDir,
        name: &EntryName,
        target: PathBuf,
    ) -> Result<(), Error> {
        self.create(parent, name, Object::Symlink(target), "create_symlink")?;
        Ok(())
    }

    pub(crate) fn timeline(&self) -> Result<(Image, Vec<Operation>), Error> {
        let state = self.state.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        Ok((state.initial.clone(), state.operations.clone()))
    }

    fn handle(&self, id: Id) -> Handle {
        Handle {
            owner: Arc::clone(&self.root.0.owner),
            id,
        }
    }

    fn id(&self, handle: &Handle) -> Result<Id, Error> {
        if Arc::ptr_eq(&self.root.0.owner, &handle.owner) {
            Ok(handle.id)
        } else {
            Err(Error::new(ErrorKind::InvalidInput))
        }
    }

    fn slot(&self, parent: &SimDir, name: &EntryName) -> Result<Slot, Error> {
        let parent = self.id(&parent.0)?;
        if name
            .as_os_str()
            .eq_ignore_ascii_case(OsStr::new(".impluvium"))
        {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        Ok(Slot::new(parent, name))
    }

    fn read<T>(&self, action: impl FnOnce(&Image) -> Result<T, Error>) -> Result<T, Error> {
        let state = self.state.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        action(&state.live)
    }

    fn mutate<T>(
        &self,
        method: &'static str,
        action: impl FnOnce(&mut State) -> Result<(T, Operation), Error>,
    ) -> Result<T, Error> {
        let mut state = self.state.lock().map_err(|_| Error::new(ErrorKind::Io))?;
        match action(&mut state) {
            Ok((value, operation)) => {
                state.update_modified_times(&operation);
                state.operations.push(operation);
                Ok(value)
            }
            Err(error) => {
                state
                    .operations
                    .push(Operation::Rejected(method, error.kind()));
                Err(error)
            }
        }
    }

    fn create(
        &self,
        parent: &SimDir,
        name: &EntryName,
        object: Object,
        method: &'static str,
    ) -> Result<Handle, Error> {
        self.mutate(method, |state| {
            let slot = self.slot(parent, name)?;
            if !state.live.names.linked(slot.parent) {
                return Err(Error::new(ErrorKind::NotFound));
            }
            if state.live.names.get(&slot).is_some() {
                return Err(Error::new(ErrorKind::AlreadyExists));
            }
            let id = state.next_id;
            state.next_id = id.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Io))?;
            state.live.names.insert(&slot, id);
            state.live.objects.insert(id, object.clone());
            Ok((self.handle(id), Operation::Create { slot, id, object }))
        })
    }

    fn change_file(
        &self,
        file: &SimWriteFile,
        change: FileChange,
        method: &'static str,
    ) -> Result<(), Error> {
        self.mutate(method, |state| {
            let id = self.id(&file.as_ref().0)?;
            let limit = if state.live.names.linked(id) {
                state.live.free() + state.live.object(id)?.len()
            } else {
                state.live.capacity
            };
            change.apply(state.live.file_mut(id)?, limit)?;
            Ok(((), Operation::File(id, change)))
        })
    }

    fn remove(&self, parent: &SimDir, name: &EntryName, directory: bool) -> Result<(), Error> {
        let method = if directory {
            "remove_dir"
        } else {
            "remove_file"
        };
        self.mutate(method, |state| {
            let slot = self.slot(parent, name)?;
            let id = state.live.lookup(&slot)?;
            let is_dir = matches!(state.live.object(id)?, Object::Directory);
            match (directory, is_dir) {
                (true, false) => return Err(Error::new(ErrorKind::NotADirectory)),
                (false, true) => return Err(Error::new(ErrorKind::IsADirectory)),
                _ => {}
            }
            if state
                .live
                .names
                .entries
                .get(&id)
                .is_some_and(|entries| !entries.is_empty())
            {
                return Err(Error::new(ErrorKind::DirectoryNotEmpty));
            }
            state.live.names.remove(&slot, id);
            Ok(((), Operation::Name(NameChange::Remove(slot, id))))
        })
    }
}

impl Tree for SimTree {
    type Dir = SimDir;
    type File = SimFile;
    type WriteFile = SimWriteFile;
    type Entries = std::vec::IntoIter<Result<EntryName, Error>>;
    type MoveSource = SimMoveSource;

    fn root(&self) -> &SimDir {
        &self.root
    }

    fn open_dir(&self, parent: &SimDir, name: &EntryName) -> Result<SimDir, Error> {
        let slot = self.slot(parent, name)?;
        self.read(|image| {
            let id = image.lookup(&slot)?;
            if matches!(image.object(id)?, Object::Directory) {
                Ok(SimDir(self.handle(id)))
            } else {
                Err(Error::new(ErrorKind::NotADirectory))
            }
        })
    }

    fn create_dir(&self, parent: &SimDir, name: &EntryName) -> Result<(), Error> {
        self.create(parent, name, Object::Directory, "create_dir")?;
        Ok(())
    }

    fn read_dir(&self, dir: &SimDir) -> Result<Self::Entries, Error> {
        let id = self.id(&dir.0)?;
        self.read(|image| {
            let entries: Vec<_> = image
                .names
                .entries
                .get(&id)
                .into_iter()
                .flat_map(BTreeMap::keys)
                .map(|name| EntryName::new(name.clone()))
                .collect();
            Ok(entries.into_iter())
        })
    }

    fn dir_id(&self, dir: &SimDir) -> Result<ObjectId, Error> {
        self.id(&dir.0).map(object_id)
    }

    fn dir_metadata(&self, dir: &SimDir) -> Result<Metadata, Error> {
        let id = self.id(&dir.0)?;
        self.read(|image| image.metadata(id))
    }

    fn entry_metadata(&self, parent: &SimDir, name: &EntryName) -> Result<Metadata, Error> {
        let slot = self.slot(parent, name)?;
        self.read(|image| image.metadata(image.lookup(&slot)?))
    }

    fn read_link(&self, parent: &SimDir, name: &EntryName) -> Result<PathBuf, Error> {
        let slot = self.slot(parent, name)?;
        self.read(|image| match image.object(image.lookup(&slot)?)? {
            Object::Symlink(target) => Ok(target.clone()),
            _ => Err(Error::new(ErrorKind::InvalidInput)),
        })
    }

    fn open_file(&self, parent: &SimDir, name: &EntryName) -> Result<SimFile, Error> {
        let slot = self.slot(parent, name)?;
        self.read(|image| {
            let id = image.lookup(&slot)?;
            image.object(id)?.as_file()?;
            Ok(SimFile(self.handle(id)))
        })
    }

    fn open_file_for_write(
        &self,
        parent: &SimDir,
        name: &EntryName,
    ) -> Result<SimWriteFile, Error> {
        self.open_file(parent, name).map(SimWriteFile)
    }

    fn create_file(&self, parent: &SimDir, name: &EntryName) -> Result<SimWriteFile, Error> {
        let file = Object::File(FileData {
            bytes: Vec::new(),
            mode: 0o600,
        });
        let handle = self.create(parent, name, file, "create_file")?;
        Ok(SimWriteFile(SimFile(handle)))
    }

    fn file_metadata(&self, file: &SimFile) -> Result<Metadata, Error> {
        let id = self.id(&file.0)?;
        self.read(|image| image.metadata(id))
    }

    fn read_at(&self, file: &SimFile, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
        let id = self.id(&file.0)?;
        self.read(|image| {
            let file = image.object(id)?.as_file()?;
            let start = usize::try_from(offset).unwrap_or(usize::MAX);
            let bytes = file.bytes.get(start..).unwrap_or_default();
            let count = buffer.len().min(bytes.len());
            for (output, input) in buffer.iter_mut().zip(bytes) {
                *output = *input;
            }
            Ok(count)
        })
    }

    fn write_at(&self, file: &SimWriteFile, offset: u64, data: &[u8]) -> Result<usize, Error> {
        let change = FileChange::Write {
            offset,
            data: data.to_vec(),
        };
        self.change_file(file, change, "write_at")?;
        Ok(data.len())
    }

    fn set_len(&self, file: &SimWriteFile, len: u64) -> Result<(), Error> {
        self.change_file(file, FileChange::Resize(len), "set_len")
    }

    fn set_unix_mode(&self, file: &SimWriteFile, mode: u32) -> Result<(), Error> {
        self.change_file(file, FileChange::Mode(mode), "set_unix_mode")
    }

    fn sync_file(&self, file: &SimWriteFile) -> Result<(), Error> {
        self.mutate("sync_file", |_| {
            Ok(((), Operation::SyncFile(self.id(&file.as_ref().0)?)))
        })
    }

    fn sync_dir(&self, dir: &SimDir) -> Result<(), Error> {
        self.mutate("sync_dir", |state| {
            let id = self.id(&dir.0)?;
            let entries = state
                .live
                .names
                .entries
                .get(&id)
                .cloned()
                .unwrap_or_default();
            Ok(((), Operation::SyncDir { id, entries }))
        })
    }

    fn bind_move_source(
        &self,
        parent: &SimDir,
        name: &EntryName,
    ) -> Result<(SimMoveSource, Metadata), Error> {
        let slot = self.slot(parent, name)?;
        self.read(|image| {
            let id = image.lookup(&slot)?;
            let source = SimMoveSource {
                parent: parent.clone(),
                name: name.clone(),
                id,
            };
            Ok((source, image.metadata(id)?))
        })
    }

    fn move_no_replace(
        &self,
        source: &SimMoveSource,
        destination_parent: &SimDir,
        destination: &EntryName,
    ) -> Result<(), Error> {
        self.mutate("move_no_replace", |state| {
            let from = self.slot(&source.parent, &source.name)?;
            let to = self.slot(destination_parent, destination)?;
            let names = &mut state.live.names;
            let id = source.id;
            if names.get(&from) != Some(id) {
                return Err(Error::new(ErrorKind::IdentityChanged));
            }
            if !names.linked(to.parent) {
                return Err(Error::new(ErrorKind::NotFound));
            }
            if names.get(&to).is_some() {
                return Err(Error::new(ErrorKind::AlreadyExists));
            }
            if names.contains_ancestor(to.parent, id) {
                return Err(Error::new(ErrorKind::InvalidInput));
            }
            names.remove(&from, id);
            names.insert(&to, id);
            Ok(((), Operation::Name(NameChange::Move { from, to, id })))
        })
    }

    fn remove_file(&self, parent: &SimDir, name: &EntryName) -> Result<(), Error> {
        self.remove(parent, name, false)
    }

    fn remove_dir(&self, parent: &SimDir, name: &EntryName) -> Result<(), Error> {
        self.remove(parent, name, true)
    }

    fn free_space(&self, dir: &SimDir) -> Result<u64, Error> {
        self.id(&dir.0)?;
        self.read(|image| Ok(image.free()))
    }
}
