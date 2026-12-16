// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Bounded streaming index with a digest-bound header and completion record.

use std::io::{self, BufRead, BufReader, Read};

use impluvium_platform::tree::{EntryName, Tree};
use impluvium_protocol::{hash::Algorithm, manifest::MAX_ENTRIES, path};
use serde::{Deserialize, Serialize};

use super::{
    Counter, Digest, Identifier, RelativePath, Store,
    codec::{FORMAT, decode, encode, version},
    store::write_all,
};
use crate::{
    Error, Result,
    operation::{CancellationToken, checkpoint},
};

const NAME: &str = "baseline";
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_BYTES: u64 = 32 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgorithm {
    Sha256,
    Blake3,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    File {
        size: Counter,
        algorithm: HashAlgorithm,
        hash: Digest,
    },
    Directory,
    Symlink {
        target: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: RelativePath,
    pub mode: Option<u32>,
    pub source_version: Identifier,
    pub content: Kind,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: u32,
    manifest_envelope_digest: Digest,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Entry { entry: Entry },
    Complete { entries: Counter, digest: Digest },
}

#[derive(Default)]
struct Sequence {
    previous: Option<RelativePath>,
    entries: usize,
}

impl Sequence {
    fn push(&mut self, entry: &Entry) -> Result<()> {
        if self.entries == MAX_ENTRIES {
            return Err(Error::SizeLimit);
        }
        if self
            .previous
            .as_ref()
            .is_some_and(|previous| previous.as_str() >= entry.path.as_str())
        {
            return Err(Error::InvalidMetadata("baseline paths must increase"));
        }
        if entry.mode.is_some_and(|mode| mode > 0o777) {
            return Err(Error::InvalidMetadata("invalid baseline mode"));
        }
        if let Kind::Symlink { target } = &entry.content {
            path::validate_symlink(entry.path.as_str(), target)?;
        }
        self.previous = Some(entry.path.clone());
        self.entries += 1;
        Ok(())
    }
}

/// Visit provisional entries and return the count only after checking the
/// footer, record count, digest, manifest binding and EOF.
pub fn read<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    manifest_envelope_digest: Digest,
    cancel: &CancellationToken,
    visit: impl FnMut(Entry) -> Result<()>,
) -> Result<Counter> {
    checkpoint(cancel)?;
    let tree = store.tree();
    let file = tree.open_file(control, &EntryName::new(NAME)?)?;
    read_file(tree, &file, Some(manifest_envelope_digest), cancel, visit)
}

/// Stage a complete baseline before replacing any existing known baseline.
/// The caller supplies file entries in strictly increasing UTF-8 path order.
pub fn write<T: Tree>(
    store: &Store<'_, T>,
    control: &T::Dir,
    manifest_envelope_digest: Digest,
    cancel: &CancellationToken,
    entries: impl IntoIterator<Item = Result<Entry>>,
) -> Result<()> {
    checkpoint(cancel)?;
    let tree = store.tree();
    let name = EntryName::new(NAME)?;
    let previous = store.open_file(control, &name)?;
    if let Some(file) = &previous {
        read_file(tree, file, None, cancel, |_| Ok(()))?;
    }
    checkpoint(cancel)?;
    store.publish(control, &name, previous.as_ref(), |file| {
        let mut position = 0;
        let mut hash = Algorithm::Sha256.hasher();
        let mut append = |line: Vec<u8>| {
            hash.update(&line);
            append_line(tree, file, &mut position, &line)
        };
        append(line(&Header {
            format: FORMAT,
            manifest_envelope_digest,
        })?)?;
        let mut sequence = Sequence::default();
        for entry in entries {
            checkpoint(cancel)?;
            let entry = entry?;
            sequence.push(&entry)?;
            append(line(&Record::Entry { entry })?)?;
        }
        let footer = line(&Record::Complete {
            entries: Counter(sequence.entries as u64),
            digest: Digest(hash.finish()),
        })?;
        checkpoint(cancel)?;
        append_line(tree, file, &mut position, &footer)?;
        checkpoint(cancel)
    })
}

fn line(record: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = encode(record)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_LINE_BYTES {
        return Err(Error::SizeLimit);
    }
    Ok(bytes)
}

fn append_line<T: Tree>(
    tree: &T,
    file: &T::WriteFile,
    position: &mut u64,
    line: &[u8],
) -> Result<()> {
    let end = *position + line.len() as u64;
    if end > MAX_BYTES {
        return Err(Error::SizeLimit);
    }
    write_all(tree, file, *position, line)?;
    *position = end;
    Ok(())
}

fn read_file<T: Tree>(
    tree: &T,
    file: &T::File,
    expected: Option<Digest>,
    cancel: &CancellationToken,
    mut visit: impl FnMut(Entry) -> Result<()>,
) -> Result<Counter> {
    let size = tree.file_metadata(file)?.len;
    if size > MAX_BYTES {
        return Err(Error::SizeLimit);
    }
    let input = TreeInput {
        tree,
        file,
        position: 0,
        size,
    };
    let mut reader = BufReader::new(input);
    let mut bytes = Vec::new();
    let mut hash = Algorithm::Sha256.hasher();
    read_line(&mut reader, &mut bytes)?;
    version(&bytes)?;
    let header: Header = decode(&bytes)?;
    if expected.is_some_and(|digest| digest != header.manifest_envelope_digest) {
        return Err(Error::BindingMismatch);
    }
    hash.update(&bytes);
    let mut sequence = Sequence::default();
    loop {
        checkpoint(cancel)?;
        read_line(&mut reader, &mut bytes)?;
        match decode(&bytes)? {
            Record::Entry { entry } => {
                sequence.push(&entry)?;
                hash.update(&bytes);
                visit(entry)?;
            }
            Record::Complete { entries, digest } => {
                if entries.0 != sequence.entries as u64 || digest != Digest(hash.finish()) {
                    return Err(Error::InvalidMetadata("baseline completion mismatch"));
                }
                if !reader.fill_buf().map_err(read_error)?.is_empty() {
                    return Err(Error::InvalidMetadata("trailing baseline data"));
                }
                if tree.read_at(file, size, &mut [0])? != 0 {
                    return Err(Error::InvalidMetadata("baseline grew during read"));
                }
                return Ok(entries);
            }
        }
    }
}

fn read_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> Result<()> {
    bytes.clear();
    reader
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_LINE_BYTES {
        return Err(Error::SizeLimit);
    }
    if bytes.last() != Some(&b'\n') {
        return Err(Error::InvalidMetadata("truncated baseline"));
    }
    Ok(())
}

fn read_error(error: io::Error) -> Error {
    let kind = error.kind();
    if kind == io::ErrorKind::UnexpectedEof {
        return Error::InvalidMetadata("truncated baseline");
    }
    if let Some(error) = error
        .into_inner()
        .and_then(|inner| inner.downcast::<impluvium_platform::error::Error>().ok())
    {
        return (*error).into();
    }
    impluvium_platform::error::Error::from(io::Error::from(kind)).into()
}

struct TreeInput<'a, T: Tree> {
    tree: &'a T,
    file: &'a T::File,
    position: u64,
    size: u64,
}

impl<T: Tree> Read for TreeInput<'_, T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = usize::try_from((self.size - self.position).min(buffer.len() as u64))
            .map_err(io::Error::other)?;
        if length == 0 {
            return Ok(0);
        }
        let buffer = buffer
            .get_mut(..length)
            .ok_or_else(|| io::Error::other("invalid read size"))?;
        let read = self
            .tree
            .read_at(self.file, self.position, buffer)
            .map_err(io::Error::other)?;
        if !(1..=length).contains(&read) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.position += read as u64;
        Ok(read)
    }
}
