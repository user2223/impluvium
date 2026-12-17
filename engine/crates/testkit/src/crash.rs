// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Power-loss exploration for a simulated tree.
//!
//! Names follow a journal. After a crash, a prefix of name changes survives,
//! at least through the last change confirmed by a Linux directory flush.
//! The weak Windows profile allows any prefix from the durable starting image.
//! File flushes confirm data and metadata in call order. Unflushed effects on
//! a file may be lost or survive in any order, and writes may survive as byte
//! ranges.
//!
//! Filesystems that reorder name changes without a journal, such as FAT and
//! exFAT, are outside this model.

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

use crate::sim_tree::{FileChange, Id, Image, NameChange, Object, Operation, ROOT, SimTree};

/// Increment when a seed can produce a different set of crash cases.
pub const MODEL_VERSION: u32 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    Linux,
    WindowsWeakNames,
}

impl Profile {
    pub const fn assumptions(self) -> &'static str {
        match self {
            Self::Linux => {
                "names follow a journal prefix at least through the last change confirmed by a \
                 directory flush. File flushes confirm data and metadata"
            }
            Self::WindowsWeakNames => {
                "names follow a journal prefix from the durable starting image regardless of \
                 directory flushes. File flushes confirm data and metadata"
            }
        }
    }
}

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

/// The visible result and replay evidence for one outcome at a crash point.
#[derive(Clone, Eq, PartialEq)]
pub struct CrashCase {
    pub seed: u64,
    pub profile: Profile,
    /// Number of namespace journal entries preserved beyond the starting image.
    pub name_prefix: usize,
    pub point: CrashPoint,
    pub operation_order: Vec<String>,
    /// Applied effects, including ones later superseded.
    pub persisted: Vec<Persisted>,
    pub visible: Vec<VisibleEntry>,
    image: Image,
}

impl CrashCase {
    /// Start a new tree with the recovered image as its durable baseline.
    pub fn restart(&self) -> SimTree {
        SimTree::from_image(self.image.clone())
    }

    fn apply_name(&mut self, call: usize, change: &NameChange) {
        self.image.names.apply(change);
        self.name_prefix += 1;
        self.persisted.push(Persisted {
            call,
            write_range: None,
        });
    }

    fn finish(mut self) -> Result<Self, Error> {
        // Check before traversal so a cycle cannot disappear with a
        // disconnected component.
        if let Err(reason) = check_directory_structure(&self.image) {
            return Err(Error::from_io(
                ErrorKind::Io,
                io::Error::other(format!(
                    "{reason}\n{self:#?}\nRecovered names: {:#?}",
                    self.image.names.entries,
                )),
            ));
        }
        self.visible = visible_entries(&mut self.image);
        Ok(self)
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
            .field("name_prefix", &self.name_prefix)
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

/// Explore each mutating call and each allowed name prefix paired with every
/// considered file outcome. Writes of up to 16 bytes explore all interior
/// interruption points. Longer writes sample boundaries using the seed.
/// Replay explores every surviving range when up to 16 bytes were accepted
/// and samples partial ranges for larger writes. At each point, the first
/// case has the shortest permitted name prefix and only confirmed file effects.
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
            let point = CrashPoint { call, write_prefix };
            Replay::new(&initial, history, seed, profile, point)?.enumerate(&mut cases)?;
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

/// Simulate power loss after the last recorded call with the shortest permitted
/// name prefix and only confirmed file effects.
pub fn crash(
    tree: &impl CrashTrace,
    seed: u64,
    profile: Profile,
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
    let replay = Replay::new(&initial, &operations, seed, profile, point)?;
    replay.case.finish().map(Some)
}

struct PendingFileEffect<'a> {
    call: usize,
    id: Id,
    change: &'a FileChange,
    ranges: Vec<Option<Range<usize>>>,
}

struct Replay<'a> {
    case: CrashCase,
    remaining_names: Vec<(usize, NameChange)>,
    pending_files: Vec<Vec<PendingFileEffect<'a>>>,
}

impl<'a> Replay<'a> {
    fn new(
        initial: &Image,
        operations: &'a [Operation],
        seed: u64,
        profile: Profile,
        point: CrashPoint,
    ) -> Result<Self, Error> {
        let mut case = CrashCase {
            seed,
            profile,
            name_prefix: 0,
            point,
            operation_order: operations.iter().map(describe).collect(),
            persisted: Vec::new(),
            visible: Vec::new(),
            image: initial.clone(),
        };
        let mut file_barriers = BTreeMap::new();
        let mut journal = Vec::new();
        let mut last_name_change = BTreeMap::new();
        let mut name_lower_bound = 0;
        for (call, operation) in operations.iter().enumerate() {
            let change = match operation.effect() {
                Some(Operation::Create { slot, id, object }) => {
                    case.image.objects.insert(*id, object.clone());
                    NameChange::Insert(slot.clone(), *id)
                }
                Some(Operation::Name(change)) => change.clone(),
                Some(Operation::SyncFile(id)) => {
                    file_barriers.insert(*id, call);
                    continue;
                }
                Some(Operation::SyncDir(id)) if profile == Profile::Linux => {
                    if let Some(&prefix) = last_name_change.get(id) {
                        name_lower_bound = name_lower_bound.max(prefix);
                    }
                    continue;
                }
                _ => continue,
            };
            for parent in change.parents() {
                last_name_change.insert(parent, journal.len() + 1);
            }
            journal.push((call, change));
        }
        let remaining_names = journal.split_off(name_lower_bound);
        for (call, change) in journal {
            case.apply_name(call, &change);
        }

        let mut pending_files = BTreeMap::<_, Vec<_>>::new();
        for (call, operation) in operations.iter().enumerate() {
            let Some(Operation::File(id, change)) = operation.effect() else {
                continue;
            };
            if file_barriers.get(id).is_some_and(|&barrier| barrier > call) {
                persist_file(
                    &mut case.image,
                    &mut case.persisted,
                    call,
                    *id,
                    change,
                    None,
                )?;
            } else {
                let effects = pending_files.entry(*id).or_default();
                effects.push(PendingFileEffect {
                    call,
                    id: *id,
                    change,
                    ranges: surviving_ranges(change, seed, call, point),
                });
            }
        }

        Ok(Self {
            case,
            remaining_names,
            pending_files: pending_files.into_values().collect(),
        })
    }

    fn enumerate(mut self, cases: &mut Vec<CrashCase>) -> Result<(), Error> {
        enumerate_contents(&self.case, &self.pending_files, cases)?;
        for (call, change) in self.remaining_names {
            self.case.apply_name(call, &change);
            enumerate_contents(&self.case, &self.pending_files, cases)?;
        }
        Ok(())
    }
}

fn surviving_ranges(
    change: &FileChange,
    seed: u64,
    call: usize,
    point: CrashPoint,
) -> Vec<Option<Range<usize>>> {
    let FileChange::Write { data, .. } = change else {
        return vec![None];
    };
    let len = if call == point.call {
        point.write_prefix.unwrap_or(data.len())
    } else {
        data.len()
    };
    if len == 0 {
        return vec![Some(0..0)];
    }
    if len <= EXHAUSTIVE_WRITE_LEN {
        return (0..len)
            .flat_map(|start| (start + 1..=len).map(move |end| Some(start..end)))
            .collect();
    }
    vec![
        Some(0..len),
        Some(rng_for_call(seed, call).partial_range(len)),
    ]
}

fn enumerate_contents(
    case: &CrashCase,
    pending_files: &[Vec<PendingFileEffect<'_>>],
    cases: &mut Vec<CrashCase>,
) -> Result<(), Error> {
    let Some((effects, other_files)) = pending_files.split_first() else {
        cases.push(case.clone().finish()?);
        return Ok(());
    };
    enumerate_file_orders(case, effects, other_files, cases)
}

fn enumerate_file_orders(
    case: &CrashCase,
    effects: &[PendingFileEffect<'_>],
    other_files: &[Vec<PendingFileEffect<'_>>],
    cases: &mut Vec<CrashCase>,
) -> Result<(), Error> {
    // End this file's replay here to drop all its remaining effects.
    enumerate_contents(case, other_files, cases)?;
    for effect in effects {
        if case.persisted.iter().any(|kept| kept.call == effect.call) {
            continue;
        }
        for range in &effect.ranges {
            let mut kept = case.clone();
            persist_file(
                &mut kept.image,
                &mut kept.persisted,
                effect.call,
                effect.id,
                effect.change,
                range.clone(),
            )?;
            enumerate_file_orders(&kept, effects, other_files, cases)?;
        }
    }
    Ok(())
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

    fn partial_range(&mut self, len: usize) -> Range<usize> {
        let start = self.below(len);
        let end = start + 1 + self.below(len - start - usize::from(start == 0));
        start..end
    }
}
