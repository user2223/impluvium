// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    fmt,
    io::{self, Read},
};

use impluvium_platform::{
    error::Error as TreeError,
    tree::{EntryKind, EntryName, Tree},
};
use impluvium_protocol::{
    fastcdc,
    hash::Algorithm,
    ids::{self, ManifestId},
    limits,
    manifest::{EntryType, MAX_CHUNKS, MAX_ENTRIES, Manifest},
    path::{self, MAX_PATH_BYTES},
};

use crate::{MAX_LAYER_ROOTS, input::read_at, snapshot::source_changed};

const MAGIC: [u8; 8] = *b"IMPLLOC\0";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = MAGIC.len() + 4 + 32 + 3 * 4;
const SOURCE_BYTES: usize = 4 + 4 + 8 + 16;
const CHUNK_BYTES: usize = 32 + 4 + 8 + 4;
pub const MAX_LOCATOR_BYTES: usize = limits::MANIFEST_BYTES;

/// A regular source file's build-time stat snapshot.
#[derive(Debug, Eq, PartialEq)]
pub struct SourceFile {
    pub root_index: u32,
    pub path: String,
    pub size: u64,
    pub mtime_ns: i128,
}

/// The physical span for a SHA-256 chunk.
#[derive(Debug, Eq, PartialEq)]
pub struct ChunkLocation {
    pub id: [u8; 32],
    pub source_index: u32,
    pub offset: u64,
    pub length: u32,
}

/// A bounded physical index for one manifest, with roots supplied by its caller.
#[derive(Debug, Eq, PartialEq)]
pub struct Locator {
    manifest_id: ManifestId,
    root_count: u32,
    sources: Vec<SourceFile>,
    chunks: Vec<ChunkLocation>,
    encoded_size: usize,
}

impl Locator {
    pub fn manifest_id(&self) -> &ManifestId {
        &self.manifest_id
    }

    pub fn root_count(&self) -> u32 {
        self.root_count
    }

    /// Sources in ascending path byte order, including empty regular files.
    pub fn sources(&self) -> &[SourceFile] {
        &self.sources
    }

    /// One location per chunk, in ascending raw chunk ID order.
    pub fn chunks(&self) -> &[ChunkLocation] {
        &self.chunks
    }

    pub(crate) fn for_manifest(
        root_count: u32,
        payload: &[u8],
        manifest: &Manifest,
        sources: Vec<SourceFile>,
    ) -> Result<Self, LocatorError> {
        let fixed_size = fixed_size(root_count, sources.len(), manifest.chunks.len())?;
        let encoded_size = sources.iter().try_fold(fixed_size, |size, source| {
            size.checked_add(source.path.len())
                .filter(|&size| size <= MAX_LOCATOR_BYTES)
                .ok_or(LocatorError::LimitExceeded)
        })?;

        let mut locations = vec![None; manifest.chunks.len()];
        let mut entries = manifest
            .entries
            .iter()
            .filter(|entry| entry.r#type.to_i32() == EntryType::Regular as i32);
        for (index, source) in sources.iter().enumerate() {
            let entry = entries.next().ok_or(LocatorError::InvalidFormat)?;
            if entry.path != source.path || entry.size != source.size {
                return Err(LocatorError::InvalidFormat);
            }
            let mut offset = 0;
            for &chunk_index in &entry.chunk_indexes {
                let chunk_index = chunk_index as usize;
                let slot = locations
                    .get_mut(chunk_index)
                    .ok_or(LocatorError::InvalidFormat)?;
                let chunk = manifest
                    .chunks
                    .get(chunk_index)
                    .ok_or(LocatorError::InvalidFormat)?;
                // Manifest entries are sorted. Keep the first path and offset.
                slot.get_or_insert((index as u32, offset));
                offset += chunk.size;
            }
        }
        if entries.next().is_some() {
            return Err(LocatorError::InvalidFormat);
        }
        let chunks = manifest
            .chunks
            .iter()
            .zip(locations)
            .map(|(chunk, location)| {
                let (source_index, offset) = location.ok_or(LocatorError::InvalidFormat)?;
                let location = ChunkLocation {
                    id: chunk
                        .id
                        .as_slice()
                        .try_into()
                        .map_err(|_| LocatorError::InvalidFormat)?,
                    source_index,
                    offset,
                    length: u32::try_from(chunk.size).map_err(|_| LocatorError::LimitExceeded)?,
                };
                check_location(&sources, &location)?;
                Ok(location)
            })
            .collect::<Result<_, LocatorError>>()?;
        Ok(Self {
            manifest_id: ids::manifest_id(payload),
            root_count,
            sources,
            chunks,
            encoded_size,
        })
    }

    /// Encode the canonical locator bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.encoded_size);
        bytes.extend(MAGIC);
        bytes.extend(VERSION.to_le_bytes());
        bytes.extend(self.manifest_id);
        bytes.extend(self.root_count.to_le_bytes());
        bytes.extend((self.sources.len() as u32).to_le_bytes());
        bytes.extend((self.chunks.len() as u32).to_le_bytes());
        for source in &self.sources {
            bytes.extend(source.root_index.to_le_bytes());
            bytes.extend((source.path.len() as u32).to_le_bytes());
            bytes.extend(source.size.to_le_bytes());
            bytes.extend(source.mtime_ns.to_le_bytes());
            bytes.extend_from_slice(source.path.as_bytes());
        }
        for chunk in &self.chunks {
            bytes.extend(chunk.id);
            bytes.extend(chunk.source_index.to_le_bytes());
            bytes.extend(chunk.offset.to_le_bytes());
            bytes.extend(chunk.length.to_le_bytes());
        }
        bytes
    }

    /// Decode a complete locator for the expected manifest payload ID.
    ///
    /// Checks the format, bounds, and manifest ID in the header. Pass trusted
    /// builder output, since chunk coverage against the manifest is established
    /// by the builder. [Self::resolve] verifies every returned chunk by hash.
    ///
    /// Reads at most the format byte limit plus one byte to detect trailing data.
    pub fn decode(reader: impl Read, expected: &ManifestId) -> Result<Self, LocatorError> {
        Self::decode_with_limit(reader, expected, MAX_LOCATOR_BYTES)
    }

    fn decode_with_limit(
        reader: impl Read,
        expected: &ManifestId,
        limit: usize,
    ) -> Result<Self, LocatorError> {
        let mut input = BoundedReader {
            reader,
            remaining: limit,
        };
        if input.field::<8>()? != MAGIC {
            return Err(LocatorError::InvalidFormat);
        }
        let version = u32::from_le_bytes(input.field()?);
        if version != VERSION {
            return Err(LocatorError::UnsupportedVersion(version));
        }
        let manifest_id = input.field()?;
        if &manifest_id != expected {
            return Err(LocatorError::ManifestMismatch);
        }
        let root_count = u32::from_le_bytes(input.field()?);
        let source_count = u32::from_le_bytes(input.field()?) as usize;
        let chunk_count = u32::from_le_bytes(input.field()?) as usize;
        let fixed_size = fixed_size(root_count, source_count, chunk_count)?;
        let mut path_budget = limit
            .checked_sub(fixed_size)
            .ok_or(LocatorError::LimitExceeded)?;

        let mut sources: Vec<SourceFile> = Vec::new();
        for _ in 0..source_count {
            let root_index = u32::from_le_bytes(input.field()?);
            let path_length = u32::from_le_bytes(input.field()?) as usize;
            if path_length > MAX_PATH_BYTES {
                return Err(LocatorError::LimitExceeded);
            }
            path_budget = path_budget
                .checked_sub(path_length)
                .ok_or(LocatorError::LimitExceeded)?;
            let size = u64::from_le_bytes(input.field()?);
            let mtime_ns = i128::from_le_bytes(input.field()?);
            let mut bytes = vec![0; path_length];
            input.read_exact(&mut bytes)?;
            let path = String::from_utf8(bytes).map_err(|_| LocatorError::InvalidFormat)?;
            if root_index >= root_count
                || path::validate_base(&path, "").is_err()
                || sources.last().is_some_and(|older| older.path >= path)
            {
                return Err(LocatorError::InvalidFormat);
            }
            sources.push(SourceFile {
                root_index,
                path,
                size,
                mtime_ns,
            });
        }

        let mut chunks: Vec<ChunkLocation> = Vec::new();
        for _ in 0..chunk_count {
            let chunk = ChunkLocation {
                id: input.field()?,
                source_index: u32::from_le_bytes(input.field()?),
                offset: u64::from_le_bytes(input.field()?),
                length: u32::from_le_bytes(input.field()?),
            };
            if chunks.last().is_some_and(|older| older.id >= chunk.id) {
                return Err(LocatorError::InvalidFormat);
            }
            check_location(&sources, &chunk)?;
            chunks.push(chunk);
        }
        let encoded_size = limit - input.remaining;
        input.finish()?;
        Ok(Self {
            manifest_id,
            root_count,
            sources,
            chunks,
            encoded_size,
        })
    }

    /// Read and verify a chunk through held roots in their original order.
    ///
    /// Every returned chunk matches the requested SHA-256 ID, even if a source
    /// directory moves during resolution. A detected source change returns
    /// [ResolveError::LibraryChanged].
    pub fn resolve<T: Tree + ?Sized>(
        &self,
        roots: &[&T],
        id: &[u8; 32],
    ) -> Result<Vec<u8>, ResolveError> {
        if roots.len() != self.root_count as usize {
            return Err(ResolveError::RootCountMismatch {
                expected: self.root_count,
                actual: roots.len(),
            });
        }
        let location = self
            .chunks
            .binary_search_by_key(id, |chunk| chunk.id)
            .ok()
            .and_then(|index| self.chunks.get(index))
            .ok_or(ResolveError::ChunkNotFound)?;
        let source = self
            .sources
            .get(location.source_index as usize)
            .ok_or(ResolveError::LibraryChanged)?;
        let &tree = roots
            .get(source.root_index as usize)
            .ok_or(ResolveError::LibraryChanged)?;
        let (parent, name) = open_parent(tree, &source.path)?;
        let parent = parent.as_ref().unwrap_or_else(|| tree.root());
        let observed = tree.entry_metadata(parent, &name)?;
        if observed.kind != EntryKind::File
            || observed.len != source.size
            || observed.modified_ns != Some(source.mtime_ns)
        {
            return Err(ResolveError::LibraryChanged);
        }
        let file = match tree.open_file(parent, &name) {
            Ok(file) => file,
            Err(error) => {
                let changed = match tree.entry_metadata(parent, &name) {
                    Ok(current) => current != observed,
                    Err(recheck_error) => source_changed(&recheck_error),
                };
                return Err(if changed {
                    ResolveError::LibraryChanged
                } else {
                    error.into()
                });
            }
        };
        if tree.file_metadata(&file)? != observed {
            return Err(ResolveError::LibraryChanged);
        }
        let mut bytes = vec![0; location.length as usize];
        let mut remaining = bytes.as_mut_slice();
        let mut offset = location.offset;
        while !remaining.is_empty() {
            let count = read_at(tree, &file, offset, remaining)?;
            if count == 0 || count > remaining.len() {
                return Err(ResolveError::LibraryChanged);
            }
            let (_, rest) = remaining.split_at_mut(count);
            remaining = rest;
            offset += count as u64;
        }

        let (parent, name) = open_parent(tree, &source.path)?;
        let parent = parent.as_ref().unwrap_or_else(|| tree.root());
        if tree.file_metadata(&file)? != observed
            || tree.entry_metadata(parent, &name)? != observed
            || Algorithm::Sha256.digest(&bytes) != *id
        {
            return Err(ResolveError::LibraryChanged);
        }
        Ok(bytes)
    }
}

fn open_parent<T: Tree + ?Sized>(
    tree: &T,
    path: &str,
) -> Result<(Option<T::Dir>, EntryName), TreeError> {
    let mut parent = None;
    let name = if let Some((ancestors, name)) = path.rsplit_once('/') {
        for component in ancestors.split('/') {
            let name = EntryName::new(component)?;
            let dir = tree.open_dir(parent.as_ref().unwrap_or_else(|| tree.root()), &name)?;
            parent = Some(dir);
        }
        name
    } else {
        path
    };
    Ok((parent, EntryName::new(name)?))
}

fn fixed_size(root_count: u32, sources: usize, chunks: usize) -> Result<usize, LocatorError> {
    if root_count == 0 {
        return Err(LocatorError::InvalidFormat);
    }
    if root_count as usize > MAX_LAYER_ROOTS || sources > MAX_ENTRIES || chunks > MAX_CHUNKS {
        return Err(LocatorError::LimitExceeded);
    }
    Ok(HEADER_BYTES + sources * SOURCE_BYTES + chunks * CHUNK_BYTES)
}

fn check_location(sources: &[SourceFile], chunk: &ChunkLocation) -> Result<(), LocatorError> {
    if chunk.length as usize > fastcdc::MAX {
        return Err(LocatorError::LimitExceeded);
    }
    let source = sources
        .get(chunk.source_index as usize)
        .ok_or(LocatorError::InvalidFormat)?;
    if chunk.length == 0
        || chunk
            .offset
            .checked_add(u64::from(chunk.length))
            .is_none_or(|end| end > source.size)
    {
        return Err(LocatorError::InvalidFormat);
    }
    Ok(())
}

struct BoundedReader<R> {
    reader: R,
    remaining: usize,
}

impl<R: Read> BoundedReader<R> {
    fn field<const N: usize>(&mut self) -> Result<[u8; N], LocatorError> {
        let mut bytes = [0; N];
        self.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn read_exact(&mut self, bytes: &mut [u8]) -> Result<(), LocatorError> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(LocatorError::LimitExceeded)?;
        self.reader.read_exact(bytes).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                LocatorError::InvalidFormat
            } else {
                LocatorError::Io(error)
            }
        })
    }

    fn finish(mut self) -> Result<(), LocatorError> {
        loop {
            match self.reader.read(&mut [0]) {
                Ok(0) => return Ok(()),
                Ok(_) if self.remaining == 0 => return Err(LocatorError::LimitExceeded),
                Ok(_) => return Err(LocatorError::InvalidFormat),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(LocatorError::Io(error)),
            }
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LocatorError {
    UnsupportedVersion(u32),
    ManifestMismatch,
    LimitExceeded,
    InvalidFormat,
    Io(io::Error),
}

impl fmt::Display for LocatorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported locator version {version}")
            }
            Self::ManifestMismatch => formatter.write_str("locator manifest ID mismatch"),
            Self::LimitExceeded => formatter.write_str("locator limit exceeded"),
            Self::InvalidFormat => formatter.write_str("invalid locator"),
            Self::Io(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for LocatorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum ResolveError {
    RootCountMismatch { expected: u32, actual: usize },
    ChunkNotFound,
    LibraryChanged,
    Tree(TreeError),
}

impl From<TreeError> for ResolveError {
    fn from(error: TreeError) -> Self {
        if source_changed(&error) {
            Self::LibraryChanged
        } else {
            Self::Tree(error)
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootCountMismatch { expected, actual } => {
                write!(
                    formatter,
                    "locator expects {expected} roots, received {actual}"
                )
            }
            Self::ChunkNotFound => formatter.write_str("chunk not found in locator"),
            Self::LibraryChanged => formatter.write_str("library changed"),
            Self::Tree(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for ResolveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tree(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const ID: ManifestId = [7; 32];

    fn header(roots: u32, sources: u32, chunks: u32) -> Vec<u8> {
        let mut bytes = b"IMPLLOC\0\x01\0\0\0".to_vec();
        bytes.extend(ID);
        bytes.extend(roots.to_le_bytes());
        bytes.extend(sources.to_le_bytes());
        bytes.extend(chunks.to_le_bytes());
        bytes
    }

    fn source(bytes: &mut Vec<u8>, root: u32, path: &[u8], size: u64) {
        bytes.extend(root.to_le_bytes());
        bytes.extend((path.len() as u32).to_le_bytes());
        bytes.extend(size.to_le_bytes());
        bytes.extend((i128::MIN + 7).to_le_bytes());
        bytes.extend_from_slice(path);
    }

    fn location(bytes: &mut Vec<u8>, source: u32, offset: u64, length: u32) {
        bytes.extend([19; 32]);
        bytes.extend(source.to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        bytes.extend(length.to_le_bytes());
    }

    #[test]
    fn version_one_fixture_preserves_bytes_and_manifest_binding() -> Result<(), LocatorError> {
        let mut bytes = header(2, 1, 1);
        source(&mut bytes, 1, b"dir/file", 9);
        location(&mut bytes, 0, 5, 4);
        let locator = Locator::decode(bytes.as_slice(), &ID)?;
        assert_eq!(locator.manifest_id(), &ID);
        assert_eq!(locator.root_count(), 2);
        assert_eq!(
            locator.sources(),
            [SourceFile {
                path: "dir/file".into(),
                root_index: 1,
                size: 9,
                mtime_ns: i128::MIN + 7,
            }]
        );
        assert_eq!(
            locator.chunks(),
            [ChunkLocation {
                id: [19; 32],
                source_index: 0,
                offset: 5,
                length: 4,
            }]
        );
        assert_eq!(locator.encode(), bytes);
        assert!(matches!(
            Locator::decode(bytes.as_slice(), &[0; 32]),
            Err(LocatorError::ManifestMismatch)
        ));
        let Some(version) = bytes.get_mut(8..12) else {
            return Err(LocatorError::InvalidFormat);
        };
        version.copy_from_slice(&2_u32.to_le_bytes());
        assert!(matches!(
            Locator::decode(bytes.as_slice(), &ID),
            Err(LocatorError::UnsupportedVersion(2))
        ));
        Ok(())
    }

    #[test]
    fn total_bytes_and_path_bytes_are_bounded() -> Result<(), LocatorError> {
        let limit = HEADER_BYTES + SOURCE_BYTES + 5;
        for size in [4, 5, 6] {
            let mut bytes = header(1, 1, 0);
            source(&mut bytes, 0, &vec![b'a'; size], 0);
            let result = Locator::decode_with_limit(bytes.as_slice(), &ID, limit);
            if size <= 5 {
                assert_eq!(result?.encode(), bytes);
            } else {
                assert!(matches!(result, Err(LocatorError::LimitExceeded)));
            }
        }
        let mut bytes = header(1, 1, 0);
        source(&mut bytes, 0, b"abcde", 0);
        bytes.extend([0, 0]);
        let mut reader = Cursor::new(bytes);
        assert!(matches!(
            Locator::decode_with_limit(&mut reader, &ID, limit),
            Err(LocatorError::LimitExceeded)
        ));
        assert_eq!(reader.position() as usize, limit + 1);

        for size in [MAX_PATH_BYTES - 1, MAX_PATH_BYTES, MAX_PATH_BYTES + 1] {
            let tail = if size.is_multiple_of(2) { "ab" } else { "a" };
            let path = "a/".repeat((size - 1) / 2) + tail;
            assert_eq!(path.len(), size);
            let mut bytes = header(1, 1, 0);
            source(&mut bytes, 0, path.as_bytes(), 0);
            let result = Locator::decode(bytes.as_slice(), &ID);
            if size <= MAX_PATH_BYTES {
                assert_eq!(result?.encode(), bytes);
            } else {
                assert!(matches!(result, Err(LocatorError::LimitExceeded)));
            }
        }
        Ok(())
    }

    #[test]
    fn table_counts_and_chunk_lengths_are_bounded() -> Result<(), LocatorError> {
        let limit = MAX_LAYER_ROOTS as u32;
        for roots in [limit - 1, limit, limit + 1] {
            let bytes = header(roots, 0, 0);
            let result = Locator::decode(bytes.as_slice(), &ID);
            if roots <= limit {
                assert_eq!(result?.root_count(), roots);
            } else {
                assert!(matches!(result, Err(LocatorError::LimitExceeded)));
            }
        }
        for (limit, counts) in [(MAX_ENTRIES, true), (MAX_CHUNKS, false)] {
            for count in [limit - 1, limit, limit + 1] {
                // A header at the count limit passes the count check and fails at EOF.
                let bytes = if counts {
                    header(1, count as u32, 0)
                } else {
                    header(1, 0, count as u32)
                };
                let result = Locator::decode(bytes.as_slice(), &ID);
                if count <= limit {
                    assert!(matches!(result, Err(LocatorError::InvalidFormat)));
                } else {
                    assert!(matches!(result, Err(LocatorError::LimitExceeded)));
                }
            }
        }
        let limit = fastcdc::MAX as u32;
        for length in [limit - 1, limit, limit + 1] {
            let mut bytes = header(1, 1, 1);
            source(&mut bytes, 0, b"a", u64::from(length));
            location(&mut bytes, 0, 0, length);
            let result = Locator::decode(bytes.as_slice(), &ID);
            if length <= limit {
                assert_eq!(result?.encode(), bytes);
            } else {
                assert!(matches!(result, Err(LocatorError::LimitExceeded)));
            }
        }
        Ok(())
    }

    #[test]
    fn malformed_locators_are_rejected() {
        let invalid = |bytes: Vec<u8>| {
            assert!(matches!(
                Locator::decode(bytes.as_slice(), &ID),
                Err(LocatorError::InvalidFormat)
            ));
        };
        for (root, path) in [(1, b"file".as_slice()), (0, b"../file"), (0, b"\xff")] {
            let mut bytes = header(1, 1, 0);
            source(&mut bytes, root, path, 0);
            invalid(bytes);
        }
        for (index, offset, length) in [(1, 0, 1), (0, 5, 1), (0, u64::MAX, 1), (0, 0, 0)] {
            let mut bytes = header(1, 1, 1);
            source(&mut bytes, 0, b"file", 5);
            location(&mut bytes, index, offset, length);
            invalid(bytes);
        }
        let mut bytes = header(1, 2, 0);
        source(&mut bytes, 0, b"file", 0);
        source(&mut bytes, 0, b"file", 0);
        invalid(bytes);

        let mut bytes = header(1, 1, 2);
        source(&mut bytes, 0, b"file", 5);
        location(&mut bytes, 0, 0, 1);
        location(&mut bytes, 0, 1, 1);
        invalid(bytes);

        let mut bytes = header(1, 0, 0);
        bytes.push(0);
        invalid(bytes);
        invalid(header(1, 1, 0));
    }
}
