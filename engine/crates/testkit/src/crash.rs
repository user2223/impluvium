// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Seeded power-loss exploration for a simulated tree.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, io,
    ops::Range,
    path::PathBuf,
};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{Metadata, Tree},
};

use crate::sim_tree::{FileChange, Id, Image, NameChange, Object, Operation, ROOT, SimTree, Slot};

/// Increment when a seed can produce a different set of crash cases.
pub const MODEL_VERSION: u32 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    Linux,
    WindowsWeakNames,
}

impl Profile {
    pub const fn assumptions(self) -> &'static str {
        match self {
            Self::Linux => "file flush confirms data and metadata; directory flush confirms names",
            Self::WindowsWeakNames => {
                "file flush confirms data and metadata; names may be lost after directory flush"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Strategy {
    /// Keep only confirmed effects.
    Loss,
    /// Attempt all unconfirmed effects in seeded order.
    Reorder,
    /// Attempt a seeded subset in call order, taking ranges of unconfirmed writes.
    Partial,
}

const STRATEGIES: [Strategy; 3] = [Strategy::Loss, Strategy::Reorder, Strategy::Partial];
const EXHAUSTIVE_WRITE_LEN: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrashPoint {
    /// Zero-based index among mutating calls, including barriers and rejected calls.
    pub call: usize,
    /// The bytes accepted before interruption, if this point is inside a write.
    pub write_prefix: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Persisted {
    pub call: usize,
    /// Byte range relative to the write in the call log.
    pub write_range: Option<Range<usize>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VisibleContents {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisibleEntry {
    pub path: PathBuf,
    pub metadata: Metadata,
    pub contents: VisibleContents,
}

/// The visible result and replay evidence for one crash point and strategy.
#[derive(Clone, Eq, PartialEq)]
pub struct CrashCase {
    pub seed: u64,
    pub profile: Profile,
    pub strategy: Strategy,
    pub point: CrashPoint,
    pub operation_order: Vec<String>,
    /// Applied effects and directory snapshots, including ones later superseded.
    pub persisted: Vec<Persisted>,
    pub visible: Vec<VisibleEntry>,
    image: Image,
}

impl CrashCase {
    /// Start a new tree with the recovered image as its durable baseline.
    pub fn restart(&self) -> SimTree {
        SimTree::from_image(self.image.clone())
    }
}

impl fmt::Debug for CrashCase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CrashCase")
            .field("seed", &self.seed)
            .field("model_version", &MODEL_VERSION)
            .field("profile", &self.profile)
            .field("assumptions", &self.profile.assumptions())
            .field("strategy", &self.strategy)
            .field("point", &self.point)
            .field("operation_order", &self.operation_order)
            .field("persisted", &self.persisted)
            .field("visible", &self.visible)
            .finish()
    }
}

/// A captured sequence of mutations and its starting state.
pub struct Trace {
    pub(crate) initial: Image,
    pub(crate) operations: Vec<Operation>,
}

/// A tree whose mutating calls can be replayed after a simulated power loss.
pub trait CrashTrace: Tree {
    fn crash_trace(&self) -> Result<Trace, Error>;
}

impl CrashTrace for SimTree {
    fn crash_trace(&self) -> Result<Trace, Error> {
        let (initial, operations) = self.timeline()?;
        Ok(Trace {
            initial,
            operations,
        })
    }
}

/// Explore every recorded mutating call and every interior byte boundary of
/// writes up to 16 bytes. Longer writes use the first, last and a seeded
/// interior byte boundary. Execute a fresh sequence before enumerating.
pub fn enumerate(
    tree: &impl CrashTrace,
    seed: u64,
    profile: Profile,
) -> Result<Vec<CrashCase>, Error> {
    let Trace {
        initial,
        operations,
    } = tree.crash_trace()?;
    let mut cases = Vec::new();
    for (call, operation) in operations.iter().enumerate() {
        let prefixes = match operation.effect() {
            Some(Operation::File(_, FileChange::Write { data, .. })) => {
                write_prefixes(data.len(), seed, call)
            }
            _ => Vec::new(),
        };
        let history = operations.get(..=call).unwrap_or_default();
        for write_prefix in prefixes.into_iter().map(Some).chain([None]) {
            for strategy in STRATEGIES {
                let point = CrashPoint { call, write_prefix };
                cases.push(replay(&initial, history, seed, profile, strategy, point)?);
            }
        }
    }
    Ok(cases)
}

fn write_prefixes(len: usize, seed: u64, call: usize) -> Vec<usize> {
    if len <= EXHAUSTIVE_WRITE_LEN {
        return (1..len).collect();
    }

    let mut rng = rng_for_call(seed, call);
    vec![1, 2 + rng.below(len - 3), len - 1]
}

/// Simulate power loss directly after the last recorded call.
pub fn crash(
    tree: &impl CrashTrace,
    seed: u64,
    profile: Profile,
    strategy: Strategy,
) -> Result<Option<CrashCase>, Error> {
    let Trace {
        initial,
        operations,
    } = tree.crash_trace()?;
    let Some(call) = operations.len().checked_sub(1) else {
        return Ok(None);
    };
    let point = CrashPoint {
        call,
        write_prefix: None,
    };
    replay(&initial, &operations, seed, profile, strategy, point).map(Some)
}

enum Effect<'a> {
    Name(NameChange),
    File(Id, &'a FileChange),
}

struct Pending<'a> {
    call: usize,
    effect: Effect<'a>,
}

fn replay(
    initial: &Image,
    operations: &[Operation],
    seed: u64,
    profile: Profile,
    strategy: Strategy,
    point: CrashPoint,
) -> Result<CrashCase, Error> {
    let mut image = initial.clone();
    let mut file_barriers = BTreeMap::new();
    let mut dir_barriers = BTreeMap::new();
    for (call, operation) in operations.iter().enumerate() {
        match operation.effect() {
            Some(Operation::Create { id, object, .. }) => {
                image.objects.insert(*id, object.clone());
            }
            Some(Operation::SyncFile(id)) => {
                file_barriers.insert(*id, call);
            }
            Some(Operation::SyncDir { id, .. }) if profile == Profile::Linux => {
                dir_barriers.insert(*id, call);
            }
            _ => {}
        }
    }

    let mut persisted = Vec::new();
    let mut pending = Vec::new();
    let mut live_names = initial.names.clone();
    let mut confirmed_objects = BTreeMap::new();
    for (call, operation) in operations.iter().enumerate() {
        let effect = match operation.effect() {
            Some(Operation::SyncDir { id, entries }) if profile == Profile::Linux => {
                let confirmed =
                    image
                        .names
                        .confirm_directory(*id, entries, &live_names, &image.objects);
                confirmed_objects.extend(confirmed.into_iter().map(|id| (id, call)));
                persisted.push(Persisted {
                    call,
                    write_range: None,
                });
                continue;
            }
            Some(Operation::File(id, change))
                if file_barriers.get(id).is_some_and(|&barrier| barrier > call) =>
            {
                persist_file(&mut image, &mut persisted, call, *id, change, None)?;
                continue;
            }
            Some(Operation::Create { slot, id, .. }) => NameChange::Insert(slot.clone(), *id),
            Some(Operation::Name(change)) => change.clone(),
            Some(Operation::File(id, change)) => {
                pending.push(Pending {
                    call,
                    effect: Effect::File(*id, change),
                });
                continue;
            }
            _ => continue,
        };
        if profile == Profile::Linux {
            live_names.apply(&effect);
        }
        if let Some(change) = pending_names(effect, &dir_barriers, call) {
            pending.push(Pending {
                call,
                effect: Effect::Name(change),
            });
        }
    }
    // A confirmed placement supersedes earlier edits to that object's name,
    // including the source side that was confirmed with the destination.
    pending.retain(|entry| match &entry.effect {
        Effect::Name(change) => confirmed_objects
            .get(&change.id())
            .is_none_or(|&confirmed| confirmed < entry.call),
        Effect::File(..) => true,
    });

    let mut rng = rng_for_call(seed, point.call);
    match strategy {
        Strategy::Loss => pending.clear(),
        Strategy::Reorder => rng.shuffle(&mut pending),
        Strategy::Partial => {}
    }
    for Pending { call, effect } in pending {
        let partial = strategy == Strategy::Partial;
        match effect {
            Effect::Name(change) => {
                if (!partial || rng.coin()) && image.names.apply(&change) {
                    persisted.push(Persisted {
                        call,
                        write_range: None,
                    });
                }
            }
            Effect::File(id, change) => {
                let prefix = if call == point.call {
                    point.write_prefix
                } else {
                    None
                };
                let range = match change {
                    FileChange::Write { data, .. } => {
                        let len = prefix.unwrap_or(data.len());
                        if partial && len > 1 {
                            Some(rng.partial_range(len))
                        } else if !partial || rng.coin() {
                            Some(0..len)
                        } else {
                            continue;
                        }
                    }
                    _ if !partial || rng.coin() => None,
                    _ => continue,
                };
                persist_file(&mut image, &mut persisted, call, id, change, range)?;
            }
        }
    }

    let mut case = CrashCase {
        seed,
        profile,
        strategy,
        point,
        operation_order: operations.iter().map(describe).collect(),
        persisted,
        visible: Vec::new(),
        image,
    };
    // Check here even in release builds so integration tests using the release
    // profile also validate the image before following any directory links.
    if let Err(reason) = check_directory_structure(&case.image) {
        return Err(Error::from_io(
            ErrorKind::Io,
            io::Error::other(format!(
                "{reason}\n{case:#?}\nRecovered names: {:#?}",
                case.image.names.entries,
            )),
        ));
    }
    case.visible = visible_entries(&mut case.image);
    Ok(case)
}

fn pending_names(
    change: NameChange,
    dir_barriers: &BTreeMap<Id, usize>,
    call: usize,
) -> Option<NameChange> {
    let pending = |slot: &Slot| {
        dir_barriers
            .get(&slot.parent)
            .is_none_or(|&barrier| barrier < call)
    };
    match change {
        // A directory snapshot covers edits to its names. An unconfirmed side
        // is still eligible if no confirmed placement supersedes the move.
        NameChange::Move { from, to, id } => match (pending(&from), pending(&to)) {
            (true, true) => Some(NameChange::Move { from, to, id }),
            (true, false) => Some(NameChange::Remove(from, id)),
            (false, true) => Some(NameChange::Insert(to, id)),
            (false, false) => None,
        },
        NameChange::Insert(ref slot, _) | NameChange::Remove(ref slot, _) => {
            pending(slot).then_some(change)
        }
    }
}

fn persist_file(
    image: &mut Image,
    persisted: &mut Vec<Persisted>,
    call: usize,
    id: Id,
    change: &FileChange,
    range: Option<Range<usize>>,
) -> Result<(), Error> {
    let capacity = image.capacity;
    let file = image.file_mut(id)?;
    let write_range = if let FileChange::Write { offset, data } = change {
        let range = range.unwrap_or(0..data.len());
        let Some(bytes) = data.get(range.clone()) else {
            return Err(Error::new(ErrorKind::InvalidInput));
        };
        file.write(*offset + range.start as u64, bytes, capacity)?;
        Some(range)
    } else {
        change.apply(file, capacity)?;
        None
    };
    persisted.push(Persisted { call, write_range });
    Ok(())
}

fn describe(operation: &Operation) -> String {
    match operation {
        Operation::File(id, FileChange::Write { offset, data }) => {
            format!(
                "Write {{ id: {id}, offset: {offset}, len: {} }}",
                data.len()
            )
        }
        Operation::Rejected(method, kind) => format!("{method} returned {}", kind.code()),
        Operation::Injected {
            description,
            effect,
        } => match effect {
            Some(operation) => format!("{description} ({})", describe(operation)),
            None => description.clone(),
        },
        _ => format!("{operation:?}"),
    }
}

fn check_directory_structure(image: &Image) -> Result<(), String> {
    let mut parents = BTreeMap::new();
    for (&parent, entries) in &image.names.entries {
        for &id in entries.values() {
            if id == ROOT {
                return Err(format!("Root has a parent entry in directory {parent}"));
            }
            if matches!(image.objects.get(&id), Some(Object::Directory))
                && let Some(previous) = parents.insert(id, parent)
            {
                return Err(format!(
                    "Directory {id} has multiple entries under directories {previous} and {parent}"
                ));
            }
        }
    }

    // Validate the forest before pruning unreachable objects so a cycle cannot
    // disappear from the diagnostics along with its disconnected component.
    let mut checked = BTreeSet::new();
    for &directory in parents.keys() {
        let mut path = BTreeSet::new();
        let mut id = directory;
        while let Some(&parent) = parents.get(&id) {
            if checked.contains(&id) {
                break;
            }
            if !path.insert(id) {
                return Err(format!("Directory {id} is its own ancestor"));
            }
            id = parent;
        }
        checked.extend(path);
    }
    Ok(())
}

fn visible_entries(image: &mut Image) -> Vec<VisibleEntry> {
    let mut reachable = BTreeSet::from([ROOT]);
    let mut pending = vec![(ROOT, PathBuf::new())];
    let mut visible = Vec::new();
    while let Some((id, path)) = pending.pop() {
        if let Some(children) = image.names.entries.get(&id) {
            for (name, &child) in children {
                reachable.insert(child);
                pending.push((child, path.join(name)));
            }
        }
        if id != ROOT
            && let Some(object) = image.objects.get(&id)
        {
            let contents = match object {
                Object::Directory => VisibleContents::Directory,
                Object::File(file) => VisibleContents::File(file.bytes.clone()),
                Object::Symlink(target) => VisibleContents::Symlink(target.clone()),
            };
            visible.push(VisibleEntry {
                path,
                metadata: object.metadata(id, image.modified_ns(id)),
                contents,
            });
        }
    }
    image.names.retain(|id| reachable.contains(id));
    image.objects.retain(|id, _| reachable.contains(id));
    visible.sort_by(|first, second| first.path.cmp(&second.path));
    visible
}

fn rng_for_call(seed: u64, call: usize) -> SplitMix64 {
    SplitMix64(seed ^ (call as u64).rotate_left(17))
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn coin(&mut self) -> bool {
        self.next() & 1 == 0
    }

    fn partial_range(&mut self, len: usize) -> Range<usize> {
        let start = self.below(len);
        let end = start + 1 + self.below(len - start - usize::from(start == 0));
        start..end
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for end in (1..values.len()).rev() {
            values.swap(self.below(end + 1), end);
        }
    }
}
