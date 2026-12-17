// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::{BTreeMap, btree_map::Entry as MapEntry},
    fmt, io, mem,
    num::NonZeroUsize,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use buffa::Message;
use impluvium_platform::tree::Tree;
use impluvium_protocol::{
    decode::{Diagnostic, Reason},
    fastcdc,
    manifest::{
        self, Chunk, Chunking, ChunkingAlgorithm, Entry, EntryType, HashAlgorithm, Header,
        Manifest, Profile, VersionMetadata,
    },
};

use crate::{
    InputEntry, InputKind, InputScan, Inventory, InventoryError, ReadError,
    chunk::{ChunkReader, FileContent},
};

/// Failure to produce a complete unsigned manifest payload.
#[derive(Debug)]
#[non_exhaustive]
pub enum BuildError {
    Inventory(InventoryError),
    Read(ReadError),
    WorkerStart(io::Error),
    WorkerPanicked,
    ConflictingChunkSize,
    InvalidManifest(Diagnostic),
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inventory(error) => fmt::Display::fmt(error, formatter),
            Self::Read(error) => fmt::Display::fmt(error, formatter),
            Self::WorkerStart(error) => {
                write!(formatter, "could not start a file worker ({error})")
            }
            Self::WorkerPanicked => formatter.write_str("file worker panicked"),
            Self::ConflictingChunkSize => formatter.write_str("chunk ID has conflicting sizes"),
            Self::InvalidManifest(diagnostic) => write!(
                formatter,
                "invalid manifest ({:?}, {})",
                diagnostic.reason, diagnostic.field
            ),
        }
    }
}

impl std::error::Error for BuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Inventory(error) => Some(error),
            Self::Read(error) => Some(error),
            Self::WorkerStart(error) => Some(error),
            _ => None,
        }
    }
}

impl From<Diagnostic> for BuildError {
    fn from(diagnostic: Diagnostic) -> Self {
        Self::InvalidManifest(diagnostic)
    }
}

/// Build and encode an unsigned v3 payload after verifying the complete source.
/// At most `workers` file reads run concurrently.
pub fn build_manifest<T: Tree + ?Sized>(
    tree: &T,
    profile: Profile,
    metadata: VersionMetadata<'_>,
    workers: NonZeroUsize,
) -> Result<Vec<u8>, BuildError> {
    let scan = Inventory::begin(tree, profile).map_err(BuildError::Inventory)?;
    let files: Vec<_> = scan
        .provisional_entries()
        .iter()
        .filter(|entry| entry.kind() == &InputKind::File)
        .map(|entry| (&scan, entry))
        .collect();
    let files = read_files(&files, workers)?;
    let inventory = scan.finish().map_err(BuildError::Inventory)?;
    let entries: Vec<_> = inventory.entries().iter().collect();
    let model = assemble(&entries, files, metadata)?;
    encode(&model, profile)
}

pub(crate) fn encode(model: &Manifest, profile: Profile) -> Result<Vec<u8>, BuildError> {
    manifest::validate(model, profile)?;
    Ok(model.encode_to_vec())
}

pub(crate) fn read_files<T: Tree + ?Sized>(
    files: &[(&InputScan<'_, T>, &InputEntry)],
    workers: NonZeroUsize,
) -> Result<Vec<FileContent>, BuildError> {
    let worker_count = workers.get().min(files.len());
    let next = AtomicUsize::new(0);
    let index_count = AtomicUsize::new(0);
    let read = || {
        let mut reader = ChunkReader::new();
        let mut result = Vec::new();
        while let Some(&(scan, entry)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            let file = reader.read(scan, entry, &index_count).inspect_err(|_| {
                next.fetch_max(files.len(), Ordering::Relaxed);
            })?;
            result.push(file);
        }
        Ok(result)
    };

    match worker_count {
        0 => Ok(Vec::new()),
        1 => read().map_err(BuildError::Read),
        _ => thread::scope(|scope| {
            let mut handles = Vec::new();
            let mut failure = None;
            for _ in 0..worker_count {
                match thread::Builder::new().spawn_scoped(scope, read) {
                    Ok(handle) => handles.push(handle),
                    Err(error) => {
                        next.fetch_max(files.len(), Ordering::Relaxed);
                        failure = Some(BuildError::WorkerStart(error));
                        break;
                    }
                }
            }

            let mut files = Vec::new();
            for handle in handles {
                match handle.join() {
                    Ok(Ok(batch)) => files.extend(batch),
                    Ok(Err(error)) => {
                        failure.get_or_insert(BuildError::Read(error));
                    }
                    Err(_) => {
                        failure.get_or_insert(BuildError::WorkerPanicked);
                    }
                }
            }
            failure.map_or(Ok(files), Err)
        }),
    }
}

struct ChunkSlot {
    size: u64,
    index: u32,
}

pub(crate) fn assemble(
    inventory_entries: &[&InputEntry],
    files: Vec<FileContent>,
    metadata: VersionMetadata<'_>,
) -> Result<Manifest, BuildError> {
    let mut by_id = BTreeMap::<_, ChunkSlot>::new();
    for chunk in files.iter().flat_map(|file| &file.chunks) {
        let count = by_id.len();
        match by_id.entry(chunk.id) {
            MapEntry::Occupied(slot) if slot.get().size != chunk.size => {
                return Err(BuildError::ConflictingChunkSize);
            }
            MapEntry::Vacant(slot) => {
                if count == manifest::MAX_CHUNKS {
                    return Err(Diagnostic {
                        reason: Reason::element_limit_exceeded,
                        field: "Manifest.chunks",
                    }
                    .into());
                }
                slot.insert(ChunkSlot {
                    size: chunk.size,
                    index: 0,
                });
            }
            MapEntry::Occupied(_) => {}
        }
    }

    let chunks = by_id
        .iter_mut()
        .enumerate()
        .map(|(index, (id, slot))| {
            slot.index = index as u32;
            Chunk {
                id: id.to_vec(),
                size: slot.size,
                ..Default::default()
            }
        })
        .collect();

    let mut entries = Vec::new();
    let mut total_size = 0;
    for file in files {
        total_size = manifest::checked_size_add(total_size, file.size)?;
        let chunk_indexes = file
            .chunks
            .iter()
            .map(|chunk| {
                by_id
                    .get(&chunk.id)
                    .map(|slot| slot.index)
                    .ok_or(Diagnostic {
                        reason: Reason::chunk_index_out_of_range,
                        field: "Entry.chunk_indexes",
                    })
            })
            .collect::<Result<_, _>>()?;
        entries.push(Entry {
            path: file.path,
            r#type: EntryType::Regular.into(),
            size: file.size,
            mode: file.mode,
            hash: file.hash.to_vec(),
            chunk_indexes,
            ..Default::default()
        });
    }
    for &input in inventory_entries {
        let entry = match input.kind() {
            InputKind::File => continue,
            InputKind::Symlink { target } => Entry {
                r#type: EntryType::Symlink.into(),
                symlink_target: target.clone(),
                ..Default::default()
            },
            InputKind::Directory => {
                let prefix = format!("{}/", input.path());
                let first =
                    inventory_entries.partition_point(|entry| entry.path() < prefix.as_str());
                if inventory_entries
                    .get(first)
                    .is_some_and(|entry| entry.path().starts_with(&prefix))
                {
                    continue;
                }
                Entry {
                    r#type: EntryType::Directory.into(),
                    mode: input.metadata().unix_mode.unwrap_or(0) & 0o777,
                    ..Default::default()
                }
            }
        };
        entries.push(Entry {
            path: input.path().into(),
            ..entry
        });
    }
    entries.sort_unstable_by(|left, right| left.path.cmp(&right.path));

    // Producer timestamps carry only the known fields.
    let mut created_at = metadata.created_at;
    let supplied_timestamp = mem::take(&mut created_at);
    created_at.seconds = supplied_timestamp.seconds;
    created_at.nanos = supplied_timestamp.nanos;
    Ok(Manifest {
        format: 3,
        game_id: metadata.game_id.into(),
        version_id: metadata.version_id.into(),
        created_at: created_at.into(),
        header: Header {
            hash_algorithm: HashAlgorithm::Sha256.into(),
            chunking: Chunking {
                algorithm: ChunkingAlgorithm::FastcdcV2020.into(),
                min_size: fastcdc::MIN as u64,
                avg_size: fastcdc::AVG as u64,
                max_size: fastcdc::MAX as u64,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        }
        .into(),
        entries,
        chunks,
        total_size,
        ..Default::default()
    })
}
