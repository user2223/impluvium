// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::BTreeMap,
    fs, io,
    num::NonZeroUsize,
    os::unix::fs::{PermissionsExt, symlink},
};

use buffa::Message;
use impluvium_builder::{BuildError, Profile, VersionMetadata, build_manifest};
use impluvium_platform::tree::RealTree;
use impluvium_protocol::{
    fastcdc,
    hash::Algorithm,
    manifest::{self, Chunk, Entry, Manifest, SourceEntry, SourceKind},
};
use serde_json::Value;

use super::{
    TestResult, TestRoot,
    corpus::{Corpus, array, expected, text},
};

pub(super) fn metadata() -> VersionMetadata<'static> {
    let mut metadata = VersionMetadata {
        game_id: "11111111-1111-1111-1111-111111111111",
        version_id: "22222222-2222-2222-2222-222222222222",
        created_at: Default::default(),
    };
    metadata.created_at.seconds = 123;
    metadata.created_at.nanos = 456;
    metadata
}

pub(super) fn decode(payload: &[u8]) -> Result<Manifest, BuildError> {
    let (model, _) = manifest::decode_payload(payload, Profile::Base)?;
    assert_eq!(model.created_at.seconds, metadata().created_at.seconds);
    assert_eq!(model.created_at.nanos, metadata().created_at.nanos);
    Ok(model)
}

fn entry<'a>(model: &'a Manifest, path: &str) -> io::Result<&'a Entry> {
    model
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .ok_or_else(|| io::Error::other(format!("missing entry {path}")))
}

fn chunk(model: &Manifest, index: u32) -> io::Result<&Chunk> {
    model
        .chunks
        .get(index as usize)
        .ok_or_else(|| io::Error::other("missing chunk"))
}

fn field<'a>(value: &'a Value, name: &str) -> io::Result<&'a Value> {
    value
        .get(name)
        .ok_or_else(|| io::Error::other(format!("missing corpus field {name}")))
}

#[test]
fn published_fastcdc_vectors_use_the_builder_read_path() -> TestResult {
    let root = TestRoot::new()?;
    let corpus = Corpus::new();
    let shard = corpus.pinned("fastcdc-000.json");
    let cases = array(field(&shard, "cases")?);
    let mut shortcut_hash = None;
    for case in cases {
        assert_eq!(text(field(case, "operation")?), "fastcdc");
        let bytes = corpus.bytes(field(field(case, "input")?, "messageHex")?);
        root.file(text(field(case, "id")?), &bytes)?;
        if shortcut_hash.is_none() && bytes.len() > fastcdc::MAX {
            let (window, _) = bytes.split_at(fastcdc::MAX);
            if fastcdc::cut(window) < fastcdc::MAX {
                root.file("single-chunk-control", window)?;
                shortcut_hash = Some(Algorithm::Sha256.digest(window));
            }
        }
    }
    let tree = RealTree::open(&root.0)?;
    let payload = build_manifest(&tree, Profile::Base, metadata(), NonZeroUsize::MIN)?;
    let model = decode(&payload)?;
    assert_eq!(model.entries.len(), cases.len() + 1);
    let shortcut = entry(&model, "single-chunk-control")?;
    let hash = shortcut_hash.ok_or_else(|| io::Error::other("missing early-cut vector"))?;
    assert_eq!(shortcut.chunk_indexes.len(), 1);
    assert_eq!(shortcut.hash.as_slice(), hash);
    for case in cases {
        let name = text(field(case, "id")?);
        let entry = entry(&model, name)?;
        let bytes = fs::read(root.0.join(name))?;
        let expected = expected(&corpus, &shard, case);
        let spans = array(field(&expected, "chunks")?);
        assert_eq!(
            entry.hash.as_slice(),
            Algorithm::Sha256.digest(&bytes),
            "{name}"
        );
        assert_eq!(entry.chunk_indexes.len(), spans.len(), "{name}");
        let mut offset = 0;
        let mut remaining = bytes.as_slice();
        for (&index, span) in entry.chunk_indexes.iter().zip(spans) {
            let chunk = chunk(&model, index)?;
            let length = text(field(span, "lengthU64")?).parse::<u64>()?;
            assert_eq!(
                offset,
                text(field(span, "offsetU64")?).parse::<u64>()?,
                "{name}"
            );
            assert_eq!(chunk.size, length, "{name}");
            let (body, rest) = remaining.split_at(usize::try_from(length)?);
            assert_eq!(
                chunk.id.as_slice(),
                Algorithm::Sha256.digest(body),
                "{name}"
            );
            remaining = rest;
            offset += chunk.size;
        }
        assert!(remaining.is_empty(), "{name}");
    }
    Ok(())
}

#[test]
fn empty_files_and_one_mebibyte_boundary() -> TestResult {
    let root = TestRoot::new()?;
    let tree = RealTree::open(&root.0)?;
    let payload = build_manifest(&tree, Profile::Base, metadata(), NonZeroUsize::MIN)?;
    let model = decode(&payload)?;
    assert!(model.entries.is_empty() && model.chunks.is_empty());

    let bytes = vec![0; fastcdc::MAX + 1];
    let (prefix, _) = bytes.split_at(fastcdc::MAX);
    root.file("empty", b"")?;
    root.file("one", prefix)?;
    root.file("over", &bytes)?;
    let payload = build_manifest(&tree, Profile::Base, metadata(), NonZeroUsize::MIN)?;
    let model = decode(&payload)?;
    let empty = entry(&model, "empty")?;
    assert_eq!(empty.size, 0);
    assert_eq!(empty.hash.as_slice(), Algorithm::Sha256.digest(b""));
    assert!(empty.chunk_indexes.is_empty());
    let one = entry(&model, "one")?;
    let over = entry(&model, "over")?;
    let [first] = one.chunk_indexes.as_slice() else {
        return Err(io::Error::other("expected one chunk at the size limit").into());
    };
    let [prefix, tail] = over.chunk_indexes.as_slice() else {
        return Err(io::Error::other("expected two chunks above the size limit").into());
    };
    assert_eq!(first, prefix);
    assert_eq!(chunk(&model, *first)?.id, one.hash);
    assert_eq!(chunk(&model, *first)?.size, fastcdc::MAX as u64);
    assert_eq!(chunk(&model, *tail)?.size, 1);
    assert_eq!(model.chunks.len(), 2);
    Ok(())
}

struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        for part in bytes.chunks_mut(8) {
            let word = self.next().to_le_bytes();
            let (prefix, _) = word.split_at(part.len());
            part.copy_from_slice(prefix);
        }
        bytes
    }
}

#[test]
fn seeded_trees_validate_and_reconstruct_every_file() -> TestResult {
    let mut generator = Generator(0x82e0_14e6_87ad_901b);
    let workers = NonZeroUsize::new(3).ok_or_else(|| io::Error::other("missing workers"))?;
    for _ in 0..5 {
        let root = TestRoot::new()?;
        let mut files = BTreeMap::new();
        let size = fastcdc::MAX + 1 + (generator.next() % 435_000) as usize;
        let large = generator.bytes(size);
        files.insert("copy".into(), large.clone());
        files.insert("nested/big".into(), large);
        files.insert("nested-".into(), Vec::new());
        for index in 0..(2 + generator.next() % 6) {
            let directory = generator.next() % 4;
            let path = match generator.next() % 3 {
                0 => format!("file-{index}"),
                1 => format!("nested-{directory}/file-{index}"),
                _ => format!("nested-{directory}/more/file-{index}"),
            };
            let size = (generator.next() % 131_072) as usize;
            files.insert(path, generator.bytes(size));
        }
        for (path, body) in &files {
            root.file(path, body)?;
            fs::set_permissions(root.0.join(path), fs::Permissions::from_mode(0o640))?;
        }
        fs::create_dir(root.0.join("empty-dir"))?;
        fs::set_permissions(root.0.join("empty-dir"), fs::Permissions::from_mode(0o750))?;
        symlink("copy", root.0.join("link"))?;

        let tree = RealTree::open(&root.0)?;
        let payload = build_manifest(&tree, Profile::Base, metadata(), workers)?;
        let model = decode(&payload)?;
        assert!(manifest::validate(&model, Profile::Base).is_ok());

        let mut source: Vec<_> = files
            .iter()
            .map(|(path, body)| SourceEntry {
                path,
                mode: 0o640,
                kind: SourceKind::File(body),
            })
            .collect();
        source.extend([
            SourceEntry {
                path: "empty-dir",
                mode: 0o750,
                kind: SourceKind::Directory,
            },
            SourceEntry {
                path: "link",
                mode: 0,
                kind: SourceKind::Symlink("copy"),
            },
        ]);
        let reference = manifest::produce(metadata(), &source).map_err(BuildError::from)?;
        assert_eq!(payload, reference.manifest.encode_to_vec());

        for (path, original) in &files {
            let entry = entry(&model, path)?;
            let mut reconstructed = Vec::new();
            for &index in &entry.chunk_indexes {
                let body = reference
                    .chunk_bytes
                    .get(index as usize)
                    .ok_or_else(|| io::Error::other("missing chunk body"))?;
                let chunk = chunk(&model, index)?;
                assert_eq!(chunk.id.as_slice(), Algorithm::Sha256.digest(body));
                assert_eq!(chunk.size, body.len() as u64);
                reconstructed.extend_from_slice(body);
            }
            assert_eq!(&reconstructed, original, "{path}");
            assert_eq!(
                entry.hash.as_slice(),
                Algorithm::Sha256.digest(&reconstructed)
            );
        }
    }
    Ok(())
}
