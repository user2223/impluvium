// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::BTreeMap,
    fs, io,
    num::NonZeroUsize,
    os::unix::fs::{MetadataExt, symlink},
    sync::atomic::AtomicBool,
    time::{Duration, UNIX_EPOCH},
};

use impluvium_builder::{
    BuildError, LayerError, LayerInput, LayerRules, LayeredBuild, Locator, Profile, ResolveError,
    build_layers, build_manifest,
};
use impluvium_platform::tree::{RealTree, Tree};
use impluvium_protocol::{decode::Reason, fastcdc, hash::Algorithm, ids};

use super::{
    TestResult, TestRoot, has_source_change,
    manifest_build::{decode, metadata},
    mutations::{Mutation, TestTree},
};

fn rules(root_index: u32, select: Option<&[&str]>, delete: &[&str]) -> LayerRules {
    LayerRules {
        root_index,
        select: select.map(|paths| paths.iter().map(|&path| path.into()).collect()),
        delete: delete.iter().map(|&path| path.into()).collect(),
    }
}

fn description(layers: Vec<LayerRules>) -> LayerInput {
    LayerInput {
        version: LayerInput::VERSION,
        layers,
    }
}

fn build<T: Tree>(roots: &[&T], input: &LayerInput) -> Result<LayeredBuild, LayerError> {
    build_layers(roots, input, Profile::Base, metadata(), NonZeroUsize::MIN)
}

#[test]
fn effective_tree_and_locator_agree_with_every_source_and_chunk() -> TestResult {
    let base = TestRoot::new()?;
    let middle = TestRoot::new()?;
    let newest = TestRoot::new()?;
    let large: Vec<_> = (0..(2 * fastcdc::MAX + 37))
        .map(|index| (index % 251) as u8)
        .collect();
    base.file("base", b"from the base")?;
    base.file("replace", b"old")?;
    base.file("remove/old", b"removed")?;
    base.file("remove-sibling", b"kept")?;
    middle.file("middle/big", &large)?;
    middle.file("replace", b"new")?;
    middle.file("remove/new", b"also removed")?;
    middle.file("ignored", b"unselected")?;
    newest.file("newest", b"from the newest layer")?;
    newest.file("newest-copy", &large)?;
    newest.file("empty", b"")?;
    fs::create_dir(newest.0.join("empty-dir"))?;
    symlink("replace", newest.0.join("link"))?;
    let trees = [
        RealTree::open(&base.0)?,
        RealTree::open(&middle.0)?,
        RealTree::open(&newest.0)?,
    ];
    let roots: Vec<_> = trees.iter().collect();
    let input = description(vec![
        LayerRules::all(0),
        rules(1, Some(&["middle/big", "replace", "remove"]), &["remove"]),
        LayerRules::all(2),
    ]);
    let build = build(&roots, &input)?;
    let model = decode(&build.manifest)?;
    assert_eq!(
        model
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        [
            "base",
            "empty",
            "empty-dir",
            "link",
            "middle/big",
            "newest",
            "newest-copy",
            "remove-sibling",
            "replace",
        ]
    );
    let physical = [&base, &middle, &newest];
    let providers = [
        ("base", 0),
        ("empty", 2),
        ("middle/big", 1),
        ("newest", 2),
        ("newest-copy", 2),
        ("remove-sibling", 0),
        ("replace", 1),
    ];
    let id = ids::manifest_id(&build.manifest);
    let bytes = build.locator.encode();
    let locator = Locator::decode(bytes.as_slice(), &id)?;
    assert_eq!(locator, build.locator);
    assert_eq!(locator.encode(), bytes);
    assert_eq!(locator.root_count(), 3);
    assert_eq!(locator.chunks().len(), model.chunks.len());
    assert_eq!(locator.sources().len(), providers.len());

    let mut expected_locations = BTreeMap::new();
    let sources = providers.into_iter().zip(locator.sources());
    for (index, ((path, provider), source)) in sources.enumerate() {
        let root = physical
            .get(provider)
            .ok_or_else(|| io::Error::other("missing fixture root"))?;
        let stat = fs::metadata(root.0.join(path))?;
        let body = fs::read(root.0.join(path))?;
        assert_eq!(source.path, path);
        assert_eq!(source.root_index as usize, provider);
        assert_eq!(source.size, stat.len());
        assert_eq!(
            source.mtime_ns,
            i128::from(stat.mtime()) * 1_000_000_000 + i128::from(stat.mtime_nsec())
        );
        let entry = model
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .ok_or_else(|| io::Error::other("missing fixture file"))?;
        assert_eq!(entry.hash.as_slice(), Algorithm::Sha256.digest(&body));
        let mut offset = 0;
        for &chunk_index in &entry.chunk_indexes {
            let chunk = model
                .chunks
                .get(chunk_index as usize)
                .ok_or_else(|| io::Error::other("missing manifest chunk"))?;
            let end = offset + usize::try_from(chunk.size)?;
            let expected = body
                .get(offset..end)
                .ok_or_else(|| io::Error::other("invalid chunk span"))?;
            let chunk_id = Algorithm::Sha256.digest(expected);
            assert_eq!(chunk.id.as_slice(), chunk_id);
            expected_locations
                .entry(chunk_id)
                .or_insert_with(|| (index, offset, expected.to_vec()));
            offset = end;
        }
        assert_eq!(offset, body.len());
    }
    for (location, chunk) in locator.chunks().iter().zip(&model.chunks) {
        assert_eq!(location.id.as_slice(), chunk.id.as_slice());
        let (index, offset, bytes) = expected_locations
            .get(&location.id)
            .ok_or_else(|| io::Error::other("unexpected locator chunk"))?;
        assert_eq!(location.source_index as usize, *index);
        assert_eq!(location.offset, *offset as u64);
        assert_eq!(location.length as usize, bytes.len());
        assert_eq!(&locator.resolve(&roots, &location.id)?, bytes);
    }
    Ok(())
}

fn below_or_equal(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1);
    *state >> 32
}

#[test]
fn seeded_layer_stacks_match_an_independent_map_model() -> TestResult {
    for seed in [1, 42, 127, 2027, 0xace2_12ef] {
        let mut state = seed;
        let mut rules_by_root = Vec::new();
        let mut physical = Vec::new();
        let mut expected = BTreeMap::new();
        for root_index in 0..(3 + next(&mut state) % 4) as u32 {
            let root = TestRoot::new()?;
            let mut candidates =
                BTreeMap::from([("data", None), ("data/sub", None), ("empty-dir", None)]);
            for path in ["a", "b", "data/a", "data/b", "data/sub/a", "data/sub/b"] {
                if !next(&mut state).is_multiple_of(3) {
                    let length = (next(&mut state) % 8) as usize;
                    let bytes = (0..length)
                        .map(|_| next(&mut state) as u8)
                        .collect::<Vec<_>>();
                    candidates.insert(path, Some(bytes));
                }
            }
            let select = next(&mut state).is_multiple_of(2).then(|| {
                candidates
                    .keys()
                    .copied()
                    .filter(|_| next(&mut state).is_multiple_of(3))
                    .collect::<Vec<_>>()
            });
            let delete: Vec<_> = ["a", "data/a", "data/sub", "empty-dir"]
                .into_iter()
                .filter(|_| next(&mut state).is_multiple_of(4))
                .collect();
            for (path, body) in candidates {
                if let Some(body) = &body {
                    root.file(path, body)?;
                } else {
                    fs::create_dir_all(root.0.join(path))?;
                }
                if select.as_ref().is_none_or(|selected| {
                    selected
                        .iter()
                        .any(|entry| below_or_equal(path, entry) || below_or_equal(entry, path))
                }) {
                    expected.insert(path, (body, root_index));
                }
            }
            expected.retain(|path, _| !delete.iter().any(|entry| below_or_equal(path, entry)));
            rules_by_root.push(rules(root_index, select.as_deref(), &delete));
            physical.push(root);
        }
        let trees = physical
            .iter()
            .map(|root| RealTree::open(&root.0))
            .collect::<Result<Vec<_>, _>>()?;
        let build = build(
            &trees.iter().collect::<Vec<_>>(),
            &description(rules_by_root),
        )?;
        let reference = TestRoot::new()?;
        for (path, (content, _)) in &expected {
            if let Some(content) = content {
                reference.file(path, content)?;
            } else {
                fs::create_dir_all(reference.0.join(path))?;
            }
        }
        let tree = RealTree::open(&reference.0)?;
        assert_eq!(
            build.manifest,
            build_manifest(&tree, Profile::Base, metadata(), NonZeroUsize::MIN)?,
            "seed {seed}"
        );
        let expected_sources = expected
            .iter()
            .filter(|(_, (body, _))| body.is_some())
            .map(|(&path, (_, root))| (path, *root));
        assert!(
            build
                .locator
                .sources()
                .iter()
                .map(|source| (source.path.as_str(), source.root_index))
                .eq(expected_sources)
        );
    }
    Ok(())
}

#[test]
fn directory_conflicts_require_deletion_and_can_be_reintroduced_later() -> TestResult {
    let base = TestRoot::new()?;
    let upper = TestRoot::new()?;
    base.file("node/child", b"directory content")?;
    upper.file("node", b"replacement")?;
    let base = RealTree::open(&base.0)?;
    let upper = RealTree::open(&upper.0)?;
    let all = description(vec![LayerRules::all(0), LayerRules::all(1)]);
    for roots in [[&base, &upper], [&upper, &base]] {
        assert!(
            matches!(build(&roots, &all), Err(LayerError::TypeConflict { root: 1, path })
                if path == "node")
        );
        let masked = description(vec![LayerRules::all(0), rules(1, None, &["node"])]);
        let masked = build(&roots, &masked)?;
        assert!(decode(&masked.manifest)?.entries.is_empty());
        assert!(masked.locator.sources().is_empty());
    }
    let empty = TestRoot::new()?;
    let empty = RealTree::open(&empty.0)?;
    let input = description(vec![
        LayerRules::all(0),
        rules(1, None, &["node"]),
        LayerRules::all(2),
    ]);
    let build = build(&[&base, &empty, &upper], &input)?;
    let [source] = build.locator.sources() else {
        return Err(io::Error::other("expected exactly one source").into());
    };
    assert_eq!((source.path.as_str(), source.root_index), ("node", 2));
    Ok(())
}

#[test]
fn invalid_rules_and_cross_layer_ambiguous_paths_are_rejected() -> TestResult {
    let base = TestRoot::new()?;
    let upper = TestRoot::new()?;
    base.file("Case/old", b"old")?;
    upper.file("case/new", b"new")?;
    let base = RealTree::open(&base.0)?;
    let upper = RealTree::open(&upper.0)?;
    let mut input = description(vec![LayerRules::all(0), LayerRules::all(1)]);
    assert!(matches!(
        build::<RealTree>(&[], &input),
        Err(LayerError::MissingBase)
    ));
    assert!(matches!(
        build(&[&base], &input),
        Err(LayerError::RootCountMismatch { .. })
    ));
    input.version += 1;
    assert!(matches!(
        build(&[&base, &upper], &input),
        Err(LayerError::UnsupportedVersion(_))
    ));
    input.version = LayerInput::VERSION;
    let Some(upper_rules) = input.layers.last_mut() else {
        return Err(io::Error::other("missing upper rule").into());
    };
    upper_rules.root_index = 0;
    assert!(matches!(
        build(&[&base, &upper], &input),
        Err(LayerError::RootOrder { .. })
    ));
    for (rule, reason) in [
        (rules(1, None, &["case", "case"]), "duplicate"),
        (rules(1, None, &["case/../new"]), "invalid"),
        (rules(1, Some(&["case/missing"]), &[]), "missing"),
    ] {
        let input = description(vec![LayerRules::all(0), rule]);
        assert!(matches!(
            (reason, build(&[&base, &upper], &input)),
            ("duplicate", Err(LayerError::DuplicatePath { .. }))
                | ("invalid", Err(LayerError::InvalidRulePath { .. }))
                | ("missing", Err(LayerError::MissingSelection { .. }))
        ));
    }
    let input = description(vec![LayerRules::all(0), LayerRules::all(1)]);
    let result = build_layers(
        &[&base, &upper],
        &input,
        Profile::WindowsPublication,
        metadata(),
        NonZeroUsize::MIN,
    );
    assert!(
        matches!(result, Err(LayerError::Build(BuildError::InvalidManifest(diagnostic)))
            if diagnostic.reason == Reason::windows_case_collision)
    );
    Ok(())
}

#[test]
fn changes_in_each_layer_require_exact_size_and_nanoseconds() -> TestResult {
    let base = TestRoot::new()?;
    let upper = TestRoot::new()?;
    let timestamp = UNIX_EPOCH + Duration::new(1_000_000, 123_456_789);
    for (root, path, body) in [(&base, "base", b"base"), (&upper, "upper", b"more")] {
        root.file(path, body)?;
        fs::File::open(root.0.join(path))?.set_modified(timestamp)?;
    }
    let base_tree = RealTree::open(&base.0)?;
    let upper_tree = RealTree::open(&upper.0)?;
    let roots = [&base_tree, &upper_tree];
    let input = description(vec![LayerRules::all(0), LayerRules::all(1)]);
    let build = build(&roots, &input)?;
    for (root, path, body) in [(&base, "base", b"base"), (&upper, "upper", b"more")] {
        let id = Algorithm::Sha256.digest(body);
        assert_eq!(build.locator.resolve(&roots, &id)?, body.as_slice());
        let path = root.0.join(path);
        let file = fs::OpenOptions::new().write(true).open(&path)?;
        file.set_modified(timestamp + Duration::from_nanos(1))?;
        assert!(matches!(
            build.locator.resolve(&roots, &id),
            Err(ResolveError::LibraryChanged)
        ));
        file.set_modified(timestamp)?;
        assert_eq!(build.locator.resolve(&roots, &id)?, body.as_slice());
        file.set_len(5)?;
        file.set_modified(timestamp)?;
        assert!(matches!(
            build.locator.resolve(&roots, &id),
            Err(ResolveError::LibraryChanged)
        ));
        fs::write(&path, b"evil")?;
        file.set_modified(timestamp)?;
        assert!(matches!(
            build.locator.resolve(&roots, &id),
            Err(ResolveError::LibraryChanged)
        ));
        root.file("donor", body)?;
        fs::File::open(root.0.join("donor"))?.set_modified(timestamp)?;
        fs::remove_file(&path)?;
        symlink("donor", path)?;
        assert!(matches!(
            build.locator.resolve(&roots, &id),
            Err(ResolveError::LibraryChanged)
        ));
    }
    Ok(())
}

#[test]
fn worker_count_traversal_and_short_reads_preserve_both_outputs() -> TestResult {
    let base = TestRoot::new()?;
    let upper = TestRoot::new()?;
    let shared = vec![42; 2 * fastcdc::MAX + 37];
    base.file("z/large", &shared)?;
    base.file("z/small", b"small")?;
    upper.file("a/large", &shared)?;
    upper.file("a/small", b"another")?;
    upper.file("empty", b"")?;
    let base = RealTree::open(&base.0)?;
    let upper = RealTree::open(&upper.0)?;
    let run = |reversed, max_read, workers| {
        let base = TestTree::new(&base, Mutation::ReadOrder { reversed, max_read });
        let upper = TestTree::new(&upper, Mutation::ReadOrder { reversed, max_read });
        let input = description(vec![LayerRules::all(0), LayerRules::all(1)]);
        let build = build_layers(&[&base, &upper], &input, Profile::Base, metadata(), workers)?;
        for chunk in build.locator.chunks() {
            let bytes = build.locator.resolve(&[&base, &upper], &chunk.id)?;
            assert_eq!(Algorithm::Sha256.digest(&bytes), chunk.id);
        }
        Ok::<_, Box<dyn std::error::Error>>(build)
    };
    let forward = run(false, usize::MAX, NonZeroUsize::MIN)?;
    let workers = NonZeroUsize::new(4).ok_or_else(|| io::Error::other("missing workers"))?;
    let backward = run(true, 8191, workers)?;
    assert_eq!(forward.manifest, backward.manifest);
    assert_eq!(forward.locator.encode(), backward.locator.encode());
    Ok(())
}

#[test]
fn final_verification_includes_unselected_files_in_each_layer() -> TestResult {
    for changed_layer in [0, 1] {
        let base = TestRoot::new()?;
        let upper = TestRoot::new()?;
        for (root, path) in [(&base, "base"), (&upper, "upper")] {
            root.file(path, b"effective file")?;
            root.file("hidden", b"unselected")?;
        }
        let base_tree = RealTree::open(&base.0)?;
        let upper_tree = RealTree::open(&upper.0)?;
        let mutation = |index, root: &TestRoot| {
            if index == changed_layer {
                Mutation::ChangeAtFinish {
                    source: root.0.join("hidden"),
                    reached_eof: AtomicBool::new(false),
                }
            } else {
                Mutation::ReadOrder {
                    reversed: false,
                    max_read: usize::MAX,
                }
            }
        };
        let base = TestTree::new(&base_tree, mutation(0, &base));
        let upper = TestTree::new(&upper_tree, mutation(1, &upper));
        let input = description(vec![
            rules(0, Some(&["base"]), &[]),
            rules(1, Some(&["upper"]), &[]),
        ]);
        let result = build(&[&base, &upper], &input);
        assert!(matches!(result, Err(LayerError::Inventory { root, error })
            if root == changed_layer && has_source_change(&error, "hidden")));
    }
    Ok(())
}
