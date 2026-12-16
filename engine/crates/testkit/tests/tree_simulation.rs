// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{collections::HashSet, io, path::PathBuf};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryKind, EntryName, Tree, sync_directories, sync_file_and_parent},
};
use impluvium_testkit::{
    crash::{
        CrashCase, CrashTrace, MODEL_VERSION, Profile, Strategy, VisibleContents, crash, enumerate,
    },
    fault_tree::{Fault, FaultTree},
    sim_tree::{SimDir, SimTree},
};

#[path = "../../platform/tests/support/sequences.rs"]
mod sequences;

use sequences::{
    MarkerBarriers, assert_kind, marker_is_published, move_to_empty_target,
    occupied_target_is_preserved, positioned_io_and_directory_barriers, preserve_occupied_target,
    publish_marker, read_contents, readable_lookup_outcomes,
};

const SEED: u64 = 0x85e2_64b1_1cb7_b292;
const STRATEGIES: [Strategy; 3] = [Strategy::Loss, Strategy::Reorder, Strategy::Partial];
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn report_model(profile: Profile) {
    println!(
        "Seed {SEED:#x}, model version {MODEL_VERSION}, {profile:?}. {}.",
        profile.assumptions(),
    );
}

fn crash_at_end(tree: &impl CrashTrace, strategy: Strategy) -> Result<CrashCase, Error> {
    crash(tree, SEED, Profile::Linux, strategy)?.ok_or_else(|| Error::new(ErrorKind::Io))
}

fn move_fixture<T: Tree>(tree: &T) -> Result<T::Dir, Error> {
    let dir = EntryName::new("destination")?;
    let name = EntryName::new("present")?;
    tree.create_dir(tree.root(), &dir)?;
    let destination = tree.open_dir(tree.root(), &dir)?;
    for (parent, bytes) in [
        (tree.root(), b"source".as_slice()),
        (&destination, b"destination".as_slice()),
    ] {
        let file = tree.create_file(parent, &name)?;
        assert_eq!(tree.write_at(&file, 0, bytes)?, bytes.len());
    }
    Ok(destination)
}

#[test]
fn simulated_positioned_io_follows_the_shared_contract() -> TestResult {
    positioned_io_and_directory_barriers(&SimTree::new())?;
    Ok(())
}

#[test]
fn simulated_modification_times_follow_files_and_parent_directories() -> TestResult {
    let tree = FaultTree::new(SimTree::new(), []);
    let root = tree.root();
    let directory = EntryName::new("directory")?;
    let name = EntryName::new("file")?;
    let advances = |before, after| {
        assert!(matches!((before, after), (Some(before), Some(after)) if before < after));
    };

    let root_before = tree.dir_metadata(root)?.modified_ns;
    tree.create_dir(root, &directory)?;
    let child = tree.open_dir(root, &directory)?;
    let root_with_dir = tree.dir_metadata(root)?.modified_ns;
    advances(root_before, root_with_dir);

    let child_before = tree.dir_metadata(&child)?.modified_ns;
    let file = tree.create_file(&child, &name)?;
    let child_with_file = tree.dir_metadata(&child)?.modified_ns;
    advances(child_before, child_with_file);
    let created = tree.file_metadata(file.as_ref())?.modified_ns;
    assert_eq!(tree.write_at(&file, 0, b"data")?, 4);
    let written = tree.file_metadata(file.as_ref())?.modified_ns;
    advances(created, written);
    tree.set_len(&file, 2)?;
    let resized = tree.file_metadata(file.as_ref())?.modified_ns;
    advances(written, resized);
    tree.set_unix_mode(&file, 0o640)?;
    assert_eq!(tree.file_metadata(file.as_ref())?.modified_ns, resized);
    assert_eq!(tree.dir_metadata(&child)?.modified_ns, child_with_file);

    let (source, _) = tree.bind_move_source(&child, &name)?;
    tree.move_no_replace(&source, root, &name)?;
    advances(child_with_file, tree.dir_metadata(&child)?.modified_ns);
    let root_after_move = tree.dir_metadata(root)?.modified_ns;
    advances(root_with_dir, root_after_move);
    assert_eq!(tree.file_metadata(file.as_ref())?.modified_ns, resized);
    tree.remove_file(root, &name)?;
    let root_after_remove = tree.dir_metadata(root)?.modified_ns;
    advances(root_after_move, root_after_remove);
    tree.remove_dir(root, &directory)?;
    advances(root_after_remove, tree.dir_metadata(root)?.modified_ns);
    Ok(())
}

#[test]
fn simulated_moves_and_lookups_follow_the_shared_contract() -> TestResult {
    let tree = SimTree::new();
    let destination = move_fixture(&tree)?;
    readable_lookup_outcomes(&tree, tree.root())?;
    preserve_occupied_target(&tree, tree.root(), &destination)?;
    move_to_empty_target(&tree, tree.root(), &destination)?;
    Ok(())
}

#[test]
fn marker_crashes_obey_the_platform_and_write_barriers() -> TestResult {
    let tree = SimTree::new();
    for profile in [Profile::Linux, Profile::WindowsWeakNames] {
        report_model(profile);
    }
    publish_marker(&tree, MarkerBarriers::ALL)?;
    assert!(marker_is_published(&tree)?);

    for profile in [Profile::Linux, Profile::WindowsWeakNames] {
        let cases = enumerate(&tree, SEED, profile)?;
        let last = cases
            .last()
            .ok_or_else(|| io::Error::other("missing crash cases"))?;
        assert_eq!(last.point.call, 14, "{last:#?}");
        for call in 0..=last.point.call {
            let at_call: Vec<_> = cases
                .iter()
                .filter(|case| case.point.call == call)
                .collect();
            let write_len = match call {
                6 => 7,
                7 => 6,
                _ => 0,
            };
            for strategy in STRATEGIES {
                assert!(
                    at_call.iter().any(|case| {
                        case.strategy == strategy && case.point.write_prefix.is_none()
                    }),
                    "{at_call:#?}",
                );
                for prefix in 1..write_len {
                    assert!(
                        at_call.iter().any(|case| {
                            case.strategy == strategy && case.point.write_prefix == Some(prefix)
                        }),
                        "{at_call:#?}",
                    );
                }
            }
        }

        for case in &cases {
            let markers: Vec<_> = case
                .visible
                .iter()
                .filter(|entry| entry.path.ends_with("marker"))
                .collect();
            assert!(markers.len() <= 1, "{case:#?}");
            if case.point.call >= 10 {
                for marker in markers {
                    assert_eq!(
                        marker.contents,
                        VisibleContents::File(b"ready\n".to_vec()),
                        "{case:#?}",
                    );
                    assert_eq!(marker.metadata.unix_mode, Some(0o640), "{case:#?}");
                }
            }

            if let Some(prefix) = case.point.write_prefix {
                assert!(
                    case.persisted
                        .iter()
                        .filter(|effect| effect.call == case.point.call)
                        .all(|effect| effect
                            .write_range
                            .as_ref()
                            .is_some_and(|range| range.end <= prefix)),
                    "{case:#?}",
                );
            }

            match profile {
                Profile::Linux if case.point.call == last.point.call => {
                    let recovered = marker_is_published(&case.restart());
                    assert!(matches!(recovered, Ok(true)), "{recovered:?}\n{case:#?}");
                }
                Profile::WindowsWeakNames if case.strategy == Strategy::Loss => {
                    assert!(case.visible.is_empty(), "{case:#?}");
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[test]
fn missing_file_flush_is_detected() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    publish_marker(
        &tree,
        MarkerBarriers {
            file: false,
            ..MarkerBarriers::ALL
        },
    )?;
    assert!(marker_is_published(&tree)?);
    let case = crash_at_end(&tree, Strategy::Loss)?;
    let recovered = marker_is_published(&case.restart());
    assert!(matches!(recovered, Ok(false)), "{recovered:?}\n{case:#?}");
    Ok(())
}

#[test]
fn missing_move_parent_flushes_are_detected_in_the_state_or_trace() -> TestResult {
    report_model(Profile::Linux);
    let confirmed_tree = SimTree::new();
    publish_marker(&confirmed_tree, MarkerBarriers::ALL)?;
    let confirmed = crash_at_end(&confirmed_tree, Strategy::Loss)?;
    for (source, destination) in [(true, false), (false, true)] {
        let tree = SimTree::new();
        publish_marker(
            &tree,
            MarkerBarriers {
                source,
                destination,
                ..MarkerBarriers::ALL
            },
        )?;
        assert!(marker_is_published(&tree)?);
        let case = crash_at_end(&tree, Strategy::Loss)?;
        let recovered = marker_is_published(&case.restart());
        assert!(
            matches!(recovered, Ok(published) if published == destination),
            "{recovered:?}\n{case:#?}",
        );
        // The destination alone can confirm the visible rename. The trace
        // still identifies which barrier the sequence omitted.
        let omitted = if source { 13 } else { 14 };
        let expected: Vec<_> = confirmed
            .operation_order
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != omitted)
            .map(|(_, label)| label.clone())
            .collect();
        assert_eq!(case.operation_order, expected, "{case:#?}");
    }
    Ok(())
}

#[test]
fn a_replacing_move_is_detected_by_the_shared_contract() -> TestResult {
    let tree = SimTree::new();
    let destination = move_fixture(&tree)?;
    assert!(!occupied_target_is_preserved(
        &tree,
        tree.root(),
        &destination,
        |binding, parent, name| {
            tree.remove_file(parent, name)?;
            tree.move_no_replace(binding, parent, name)
        },
    )?);
    let name = EntryName::new("present")?;
    assert_kind(tree.entry_metadata(tree.root(), &name), ErrorKind::NotFound);
    assert_eq!(
        read_contents(&tree, &destination, &name)?.as_slice(),
        b"source"
    );
    Ok(())
}

#[test]
fn short_write_returns_only_the_count_accepted_by_the_backend() -> TestResult {
    report_model(Profile::Linux);
    let tree = FaultTree::new(SimTree::new(), [(1, Fault::ShortWrite { bytes: 2 })]);
    let name = EntryName::new("marker")?;
    let file = tree.create_file(tree.root(), &name)?;
    drop(tree.open_file(tree.root(), &name)?);
    let count = tree.write_at(&file, 0, b"ready")?;
    sync_file_and_parent(&tree, &file, tree.root())?;

    let case = crash_at_end(&tree, Strategy::Loss)?;
    assert_eq!(count, 2, "{case:#?}");
    assert_recovered_bytes(&case, &name, b"re");
    Ok(())
}

#[test]
fn torn_write_reports_io_and_leaves_only_the_selected_range() -> TestResult {
    report_model(Profile::Linux);
    let tree = FaultTree::new(SimTree::new(), [(4, Fault::TornWrite { range: 1..3 })]);
    let name = EntryName::new("marker")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"abcdef")?, 6);
    sync_file_and_parent(&tree, &file, tree.root())?;

    let result = tree.write_at(&file, 2, b"WXYZ");
    let lost = crash_at_end(&tree, Strategy::Loss)?;
    let reordered = crash_at_end(&tree, Strategy::Reorder)?;
    assert!(
        matches!(result, Err(error) if error.kind() == ErrorKind::Io),
        "{lost:#?}",
    );
    assert_recovered_bytes(&lost, &name, b"abcdef");
    assert_recovered_bytes(&reordered, &name, b"abcXYf");
    Ok(())
}

#[test]
fn torn_write_reports_the_range_accepted_by_a_short_backend() -> TestResult {
    report_model(Profile::Linux);
    let inner = FaultTree::new(SimTree::new(), [(4, Fault::ShortWrite { bytes: 1 })]);
    let tree = FaultTree::new(inner, [(4, Fault::TornWrite { range: 1..3 })]);
    let name = EntryName::new("marker")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"abcdef")?, 6);
    sync_file_and_parent(&tree, &file, tree.root())?;

    let result = tree.write_at(&file, 2, b"WXYZ");
    let case = crash_at_end(&tree, Strategy::Reorder)?;
    let error = result
        .err()
        .ok_or_else(|| io::Error::other(format!("expected a torn write error\n{case:#?}")))?;
    assert_eq!(error.kind(), ErrorKind::Io, "{case:#?}");
    let cause = std::error::Error::source(&error).map(ToString::to_string);
    assert_eq!(
        cause.as_deref(),
        Some("torn write accepted bytes 1..2"),
        "{case:#?}",
    );
    assert_eq!(case.point.call, 4, "{case:#?}");
    assert!(
        case.operation_order
            .last()
            .is_some_and(|call| call.contains("accepted 1..2")),
        "{case:#?}",
    );
    assert_recovered_bytes(&case, &name, b"abcXef");
    Ok(())
}

#[test]
fn injected_file_and_directory_flush_errors_leave_the_step_unconfirmed() -> TestResult {
    report_model(Profile::Linux);
    for failed in [2, 3] {
        let tree = FaultTree::new(SimTree::new(), [(failed, Fault::FlushError)]);
        let name = EntryName::new("marker")?;
        let file = tree.create_file(tree.root(), &name)?;
        assert_eq!(tree.write_at(&file, 0, b"ready")?, 5);

        let result = sync_file_and_parent(&tree, &file, tree.root());
        let lost = crash_at_end(&tree, Strategy::Loss)?;
        assert!(
            matches!(result, Err(error) if error.kind() == ErrorKind::Io),
            "fault at call {failed}\n{lost:#?}",
        );
        assert_eq!(lost.point.call, failed, "{lost:#?}");
        let method = if failed == 2 { "sync_file" } else { "sync_dir" };
        let label = format!("{method} injected FlushError at call {failed}, returned io");
        assert_eq!(
            lost.operation_order.last().map(String::as_str),
            Some(label.as_str()),
            "{lost:#?}",
        );
        assert!(lost.visible.is_empty(), "fault at call {failed}\n{lost:#?}");
        tree.sync_dir(tree.root())?;
        let named = crash_at_end(&tree, Strategy::Loss)?;
        assert_eq!(named.point.call, failed + 1, "{named:#?}");
        let expected: &[u8] = if failed == 2 { b"" } else { b"ready" };
        assert_recovered_bytes(&named, &name, expected);

        sync_file_and_parent(&tree, &file, tree.root())?;
        let retried = crash_at_end(&tree, Strategy::Loss)?;
        assert_recovered_bytes(&retried, &name, b"ready");
        let cases = enumerate(&tree, SEED, Profile::Linux)?;
        assert_eq!(
            cases
                .iter()
                .find(|case| { case.point == lost.point && case.strategy == Strategy::Loss }),
            Some(&lost),
        );
    }
    Ok(())
}

fn assert_recovered_bytes(case: &CrashCase, name: &EntryName, expected: &[u8]) {
    let restarted = case.restart();
    let bytes = read_contents(&restarted, restarted.root(), name);
    assert!(
        bytes
            .as_ref()
            .is_ok_and(|bytes| bytes.as_slice() == expected),
        "expected bytes {expected:?}, recovered {bytes:?}\n{case:#?}",
    );
}

#[test]
fn replay_is_deterministic_for_fresh_runs() -> TestResult {
    let first = SimTree::new();
    let second = SimTree::new();
    publish_marker(&first, MarkerBarriers::ALL)?;
    publish_marker(&second, MarkerBarriers::ALL)?;
    for profile in [Profile::Linux, Profile::WindowsWeakNames] {
        report_model(profile);
        let first = enumerate(&first, SEED, profile)?;
        let second = enumerate(&second, SEED, profile)?;
        assert_eq!(first.len(), second.len());
        for (first, second) in first.iter().zip(&second) {
            assert_eq!(first, second);
        }
    }
    Ok(())
}

#[test]
fn seeded_strategies_reorder_writes_and_keep_strict_ranges() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    let name = EntryName::new("marker")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"base....")?, 8);
    sync_file_and_parent(&tree, &file, tree.root())?;
    for bytes in [b"aaaa", b"bbbb", b"cccc"] {
        assert_eq!(tree.write_at(&file, 4, bytes)?, bytes.len());
    }

    let partial = crash_at_end(&tree, Strategy::Partial)?;
    let ranges: Vec<_> = partial
        .persisted
        .iter()
        .filter(|effect| effect.call >= 4)
        .filter_map(|effect| effect.write_range.clone())
        .collect();
    assert_eq!(ranges.len(), 3, "{partial:#?}");
    assert!(
        ranges
            .iter()
            .all(|range| !range.is_empty() && range.len() < 4),
        "{partial:#?}",
    );

    let loss = crash_at_end(&tree, Strategy::Loss)?;
    assert_recovered_bytes(&loss, &name, b"base....");

    let reordered = crash_at_end(&tree, Strategy::Reorder)?;
    let order: Vec<_> = reordered
        .persisted
        .iter()
        .filter(|effect| effect.call >= 4)
        .map(|effect| effect.call)
        .collect();
    assert_ne!(order.as_slice(), &[4, 5, 6], "{reordered:#?}");
    let recovered = reordered.restart();
    let bytes = read_contents(&recovered, recovered.root(), &name);
    assert!(
        matches!(bytes, Ok(bytes) if bytes.starts_with(b"base")),
        "{reordered:#?}",
    );
    Ok(())
}

#[test]
fn directory_flushes_confirm_names_independently_of_file_data() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    let dir_name = EntryName::new("child")?;
    let marker = EntryName::new("marker")?;
    tree.create_dir(tree.root(), &dir_name)?;
    let dir = tree.open_dir(tree.root(), &dir_name)?;
    let file = tree.create_file(&dir, &marker)?;
    assert_eq!(tree.write_at(&file, 0, b"ready")?, 5);
    tree.sync_dir(&dir)?;

    let unreachable = crash_at_end(&tree, Strategy::Loss)?;
    assert!(unreachable.visible.is_empty(), "{unreachable:#?}");
    tree.sync_dir(tree.root())?;
    let named = crash_at_end(&tree, Strategy::Loss)?;
    let recovered = named.restart();
    let read = recovered
        .open_dir(recovered.root(), &dir_name)
        .and_then(|dir| read_contents(&recovered, &dir, &marker));
    assert!(matches!(read, Ok(bytes) if bytes.is_empty()), "{named:#?}");

    tree.sync_file(&file)?;
    let (source, _) = tree.bind_move_source(&dir, &marker)?;
    let renamed = EntryName::new("renamed")?;
    tree.move_no_replace(&source, &dir, &renamed)?;
    tree.sync_dir(&dir)?;
    let case = crash_at_end(&tree, Strategy::Loss)?;
    let recovered = case.restart();
    let read = recovered
        .open_dir(recovered.root(), &dir_name)
        .and_then(|dir| read_contents(&recovered, &dir, &renamed));
    assert!(
        matches!(read, Ok(bytes) if bytes.as_slice() == b"ready"),
        "{case:#?}",
    );
    assert_kind(
        recovered.file_metadata(file.as_ref()),
        ErrorKind::InvalidInput,
    );
    Ok(())
}

fn move_into_durable_directories(tree: &SimTree, name: &EntryName) -> Result<SimDir, Error> {
    let source_name = EntryName::new("source")?;
    let target_name = EntryName::new("target")?;
    tree.create_dir(tree.root(), &source_name)?;
    tree.create_dir(tree.root(), &target_name)?;
    let source = tree.open_dir(tree.root(), &source_name)?;
    let target = tree.open_dir(tree.root(), &target_name)?;
    let file = tree.create_file(&source, name)?;
    sync_file_and_parent(tree, &file, &source)?;
    tree.sync_dir(&target)?;
    tree.sync_dir(tree.root())?;
    let (binding, _) = tree.bind_move_source(&source, name)?;
    tree.move_no_replace(&binding, &target, name)?;
    Ok(target)
}

#[test]
fn directory_flush_pins_absence_after_move_and_unlink() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    let name = EntryName::new("x")?;
    let target = move_into_durable_directories(&tree, &name)?;
    tree.remove_file(&target, &name)?;
    tree.sync_dir(&target)?;

    let target_name = EntryName::new("target")?;
    for seed in 0..16 {
        for strategy in STRATEGIES {
            let case = crash(&tree, seed, Profile::Linux, strategy)?
                .ok_or_else(|| Error::new(ErrorKind::Io))?;
            let recovered = case.restart();
            let target = recovered.open_dir(recovered.root(), &target_name)?;
            assert!(recovered.read_dir(&target)?.next().is_none(), "{case:#?}");
        }
    }
    Ok(())
}

#[test]
fn directory_flush_pins_recreated_name_and_allows_source_loss() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    let name = EntryName::new("x")?;
    let target = move_into_durable_directories(&tree, &name)?;
    let original = tree.entry_metadata(&target, &name)?.id;
    tree.remove_file(&target, &name)?;
    let file = tree.create_file(&target, &name)?;
    let replacement = tree.file_metadata(file.as_ref())?.id;
    tree.sync_dir(&target)?;

    let source_name = EntryName::new("source")?;
    let target_name = EntryName::new("target")?;
    let mut source_retained = None;
    let mut source_lost = None;
    for seed in 0..16 {
        for strategy in STRATEGIES {
            let case = crash(&tree, seed, Profile::Linux, strategy)?
                .ok_or_else(|| Error::new(ErrorKind::Io))?;
            let recovered = case.restart();
            let target = recovered.open_dir(recovered.root(), &target_name)?;
            let found = recovered.entry_metadata(&target, &name);
            assert!(
                matches!(found, Ok(metadata) if metadata.id == replacement),
                "{found:?}\n{case:#?}",
            );
            let source = recovered.open_dir(recovered.root(), &source_name)?;
            match recovered.entry_metadata(&source, &name) {
                Ok(metadata) => {
                    assert_eq!(metadata.id, original, "{case:#?}");
                    source_retained = Some(case);
                }
                Err(error) => {
                    assert_eq!(error.kind(), ErrorKind::NotFound, "{case:#?}");
                    source_lost = Some(case);
                }
            }
        }
    }
    assert!(source_retained.is_some(), "{source_lost:#?}");
    assert!(source_lost.is_some(), "{source_retained:#?}");
    Ok(())
}

#[test]
fn directory_renames_recover_without_cycles_or_multiple_parents() -> TestResult {
    let tree = SimTree::new();
    let root = tree.root();
    let a = EntryName::new("a")?;
    let b = EntryName::new("b")?;
    tree.create_dir(root, &a)?;
    let a_dir = tree.open_dir(root, &a)?;
    tree.create_dir(&a_dir, &b)?;
    let b_dir = tree.open_dir(&a_dir, &b)?;
    sync_directories(&tree, &[&b_dir, &a_dir, root])?;

    let (b_source, _) = tree.bind_move_source(&a_dir, &b)?;
    tree.move_no_replace(&b_source, root, &b)?;
    let (a_source, _) = tree.bind_move_source(root, &a)?;
    tree.move_no_replace(&a_source, &b_dir, &a)?;
    tree.sync_dir(&b_dir)?;

    let expected = [PathBuf::from("b"), PathBuf::from("b").join("a")];
    for profile in [Profile::Linux, Profile::WindowsWeakNames] {
        report_model(profile);
        for seed in 0..64 {
            let cases = enumerate(&tree, seed, profile)?;
            let final_point = cases
                .last()
                .ok_or_else(|| io::Error::other("missing crash cases"))?
                .point;
            for case in cases {
                let recovered = case.restart();
                let root = recovered.root();
                let mut seen = HashSet::from([recovered.dir_id(root)?]);
                let mut pending = vec![root.clone()];
                while let Some(dir) = pending.pop() {
                    for name in recovered.read_dir(&dir)? {
                        let child = recovered.open_dir(&dir, &name?)?;
                        let id = recovered.dir_id(&child)?;
                        assert!(seen.insert(id), "repeated directory {id:?}\n{case:#?}");
                        pending.push(child);
                    }
                }

                if profile == Profile::Linux && case.point == final_point {
                    let paths = case.visible.iter().map(|entry| &entry.path);
                    assert!(paths.eq(expected.iter()), "{case:#?}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn simulated_links_and_foreign_handles_remain_confined() -> TestResult {
    let tree = SimTree::new();
    let other = SimTree::new();
    let link = EntryName::new("link")?;
    let target = PathBuf::from("../target");
    tree.create_symlink(tree.root(), &link, target.clone())?;
    assert_eq!(tree.read_link(tree.root(), &link)?, target);
    assert_eq!(
        tree.entry_metadata(tree.root(), &link)?.kind,
        EntryKind::Symlink,
    );
    assert_kind(tree.open_dir(tree.root(), &link), ErrorKind::NotADirectory);
    assert_kind(tree.open_file(tree.root(), &link), ErrorKind::InvalidInput);
    assert_kind(
        tree.create_file(tree.root(), &link),
        ErrorKind::AlreadyExists,
    );
    let (binding, _) = tree.bind_move_source(tree.root(), &link)?;
    for name in [".impluvium", ".IMPLUVIUM"] {
        let name = EntryName::new(name)?;
        assert_kind(
            tree.create_dir(tree.root(), &name),
            ErrorKind::PermissionDenied,
        );
        assert_kind(
            tree.move_no_replace(&binding, tree.root(), &name),
            ErrorKind::PermissionDenied,
        );
    }
    assert_kind(other.dir_id(tree.root()), ErrorKind::InvalidInput);
    assert_kind(
        other.move_no_replace(&binding, other.root(), &link),
        ErrorKind::InvalidInput,
    );
    tree.remove_file(tree.root(), &link)?;
    assert_kind(tree.read_link(tree.root(), &link), ErrorKind::NotFound);
    assert_kind(
        tree.move_no_replace(&binding, tree.root(), &link),
        ErrorKind::IdentityChanged,
    );
    Ok(())
}

#[test]
fn capacity_and_held_identities_survive_failed_mutations() -> TestResult {
    let tree = SimTree::with_capacity(4);
    let name = EntryName::new("file")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 1, b"ab")?, 2);
    assert_eq!(tree.free_space(tree.root())?, 1);
    let original = tree.file_metadata(file.as_ref())?;
    let (source, _) = tree.bind_move_source(tree.root(), &name)?;
    assert_kind(tree.set_len(&file, 5), ErrorKind::DiskFull);
    assert_eq!(tree.file_metadata(file.as_ref())?, original);
    tree.remove_file(tree.root(), &name)?;
    assert_eq!(tree.free_space(tree.root())?, 4);
    let replacement = tree.create_file(tree.root(), &name)?;
    assert_ne!(tree.file_metadata(replacement.as_ref())?.id, original.id);
    assert_kind(
        tree.move_no_replace(&source, tree.root(), &EntryName::new("target")?),
        ErrorKind::IdentityChanged,
    );
    assert_eq!(tree.file_metadata(file.as_ref())?, original);
    Ok(())
}

#[test]
fn high_unix_permission_bits_are_rejected_without_changing_the_mode() -> TestResult {
    report_model(Profile::Linux);
    let tree = SimTree::new();
    let name = EntryName::new("file")?;
    let file = tree.create_file(tree.root(), &name)?;
    tree.set_unix_mode(&file, 0o640)?;
    assert_kind(tree.set_unix_mode(&file, 0o1755), ErrorKind::InvalidInput);
    assert_eq!(tree.file_metadata(file.as_ref())?.unix_mode, Some(0o640));
    sync_file_and_parent(&tree, &file, tree.root())?;

    let case = crash_at_end(&tree, Strategy::Loss)?;
    let recovered = case.restart();
    let metadata = recovered.entry_metadata(recovered.root(), &name);
    assert!(
        matches!(metadata, Ok(metadata) if metadata.unix_mode == Some(0o640)),
        "{metadata:?}\n{case:#?}",
    );
    Ok(())
}
