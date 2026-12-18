// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![allow(
    clippy::disallowed_macros,
    reason = "test fixtures report to the test harness"
)]

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use impluvium_platform::{
    error::{Error, ErrorKind},
    tree::{EntryKind, EntryName, Tree, sync_directories, sync_file_and_parent},
};
use impluvium_testkit::{
    crash::{CrashCase, CrashTrace, MODEL_VERSION, Profile, VisibleContents, crash, enumerate},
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
type TestResult = Result<(), Box<dyn std::error::Error>>;

fn report_model(profile: Profile) {
    println!(
        "Seed {SEED:#x}, model version {MODEL_VERSION}, {profile:?}. {}.",
        profile.assumptions(),
    );
}

fn crash_at_end(tree: &impl CrashTrace) -> Result<CrashCase, Error> {
    crash(tree, SEED, Profile::Linux)?.ok_or_else(|| Error::new(ErrorKind::Io))
}

fn only_final_case(tree: &impl CrashTrace) -> Result<CrashCase, Error> {
    let mut cases = enumerate(tree, SEED, Profile::Linux)?;
    let case = cases.pop().ok_or_else(|| Error::new(ErrorKind::Io))?;
    assert!(
        cases
            .last()
            .is_none_or(|earlier| earlier.point.call < case.point.call),
        "{case:#?}",
    );
    Ok(case)
}

fn crash_with_full_write(tree: &impl CrashTrace, len: usize) -> Result<CrashCase, Error> {
    let cases = enumerate(tree, SEED, Profile::Linux)?;
    let call = cases
        .last()
        .ok_or_else(|| Error::new(ErrorKind::Io))?
        .point
        .call;
    cases
        .into_iter()
        .find(|case| {
            case.point.call == call
                && case.point.write_prefix.is_none()
                && case
                    .persisted
                    .iter()
                    .any(|effect| effect.call == call && effect.write_range == Some(0..len))
        })
        .ok_or_else(|| Error::new(ErrorKind::Io))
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
            for write_prefix in (1..write_len).map(Some).chain([None]) {
                assert!(
                    at_call
                        .iter()
                        .any(|case| case.point.write_prefix == write_prefix),
                    "{at_call:#?}",
                );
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
                Profile::WindowsWeakNames if case.name_prefix == 0 => {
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
    let case = crash_at_end(&tree)?;
    let recovered = marker_is_published(&case.restart());
    assert!(matches!(recovered, Ok(false)), "{recovered:?}\n{case:#?}");
    Ok(())
}

#[test]
fn move_parent_flushes_confirm_the_rename_and_trace_omissions() -> TestResult {
    report_model(Profile::Linux);
    let confirmed_tree = SimTree::new();
    publish_marker(&confirmed_tree, MarkerBarriers::ALL)?;
    let confirmed = crash_at_end(&confirmed_tree)?;
    for (source, destination) in [(true, false), (false, true), (false, false)] {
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
        let case = crash_at_end(&tree)?;
        let recovered = marker_is_published(&case.restart());
        assert!(
            matches!(recovered, Ok(published) if published == (source || destination)),
            "{recovered:?}\n{case:#?}",
        );
        // Either affected parent confirms the rename. The trace identifies
        // each omitted barrier.
        let expected: Vec<_> = confirmed
            .operation_order
            .iter()
            .enumerate()
            .filter(|(index, _)| (*index != 13 || destination) && (*index != 14 || source))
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

    let case = crash_at_end(&tree)?;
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
    let lost = crash_at_end(&tree)?;
    let written = crash_with_full_write(&tree, 2)?;
    assert!(
        matches!(result, Err(error) if error.kind() == ErrorKind::Io),
        "{lost:#?}",
    );
    assert_recovered_bytes(&lost, &name, b"abcdef");
    assert_recovered_bytes(&written, &name, b"abcXYf");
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
    let case = crash_with_full_write(&tree, 1)?;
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
        let lost = crash_at_end(&tree)?;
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
        let named = crash_at_end(&tree)?;
        assert_eq!(named.point.call, failed + 1, "{named:#?}");
        let expected: &[u8] = if failed == 2 { b"" } else { b"ready" };
        assert_recovered_bytes(&named, &name, expected);

        sync_file_and_parent(&tree, &file, tree.root())?;
        let retried = crash_at_end(&tree)?;
        assert_recovered_bytes(&retried, &name, b"ready");
        let cases = enumerate(&tree, SEED, Profile::Linux)?;
        assert_eq!(
            cases.iter().find(|case| case.point == lost.point),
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
fn sampled_large_write_outcomes_are_deterministic_for_fresh_runs() -> TestResult {
    let first = SimTree::new();
    let second = SimTree::new();
    let name = EntryName::new("file")?;
    let data = [1; 17];
    for tree in [&first, &second] {
        let file = tree.create_file(tree.root(), &name)?;
        tree.sync_dir(tree.root())?;
        assert_eq!(tree.write_at(&file, 0, &data)?, data.len());
    }
    for profile in [Profile::Linux, Profile::WindowsWeakNames] {
        report_model(profile);
        let first = enumerate(&first, SEED, profile)?;
        let second = enumerate(&second, SEED, profile)?;
        assert_eq!(first, second);

        let writes: Vec<_> = first
            .iter()
            .filter(|case| case.point.call == 2 && case.name_prefix == 1)
            .collect();
        let prefixes: HashSet<_> = writes
            .iter()
            .filter_map(|case| case.point.write_prefix)
            .collect();
        assert_eq!(prefixes.len(), 3);
        let last_prefix = data.len() - 1;
        assert!(prefixes.contains(&1) && prefixes.contains(&last_prefix));
        assert_eq!(
            writes
                .iter()
                .filter(|case| case.point.write_prefix == Some(last_prefix))
                .count(),
            1 + last_prefix * (last_prefix + 1) / 2,
        );
        for case in &writes {
            if let Some(range) = case
                .persisted
                .iter()
                .find(|effect| effect.call == 2)
                .and_then(|effect| effect.write_range.as_ref())
            {
                assert!(!range.is_empty(), "{case:#?}");
                assert!(
                    range.end <= case.point.write_prefix.unwrap_or(data.len()),
                    "{case:#?}",
                );
            }
        }
        let completed: Vec<_> = writes
            .into_iter()
            .filter(|case| case.point.write_prefix.is_none())
            .map(|case| {
                case.persisted
                    .iter()
                    .find(|effect| effect.call == 2)
                    .and_then(|effect| effect.write_range.clone())
            })
            .collect();
        assert_eq!(completed.len(), 3);
        assert!(completed.contains(&None) && completed.contains(&Some(0..data.len())));
        assert!(
            completed
                .iter()
                .flatten()
                .any(|range| range.len() < data.len())
        );
    }
    Ok(())
}

#[test]
fn single_file_recovery_covers_every_accepted_write_range() -> TestResult {
    let tree = SimTree::new();
    let name = EntryName::new("marker")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"abcde")?, 5);
    sync_file_and_parent(&tree, &file, tree.root())?;
    assert_eq!(tree.write_at(&file, 1, b"XYZ")?, 3);

    let cases = enumerate(&tree, SEED, Profile::Linux)?;
    for (write_prefix, len) in [(Some(1), 1), (Some(2), 2), (None, 3)] {
        let mut expected = HashSet::from([
            (None, b"abcde"),
            (Some(0..1), b"aXcde"),
            (Some(0..2), b"aXYde"),
            (Some(0..3), b"aXYZe"),
            (Some(1..2), b"abYde"),
            (Some(1..3), b"abYZe"),
            (Some(2..3), b"abcZe"),
        ]);
        expected.retain(|(range, _)| range.as_ref().is_none_or(|range| range.end <= len));
        for case in cases
            .iter()
            .filter(|case| case.point.call == 4 && case.point.write_prefix == write_prefix)
        {
            assert_eq!(case.name_prefix, 1, "{case:#?}");
            let range = case
                .persisted
                .iter()
                .find(|effect| effect.call == 4)
                .and_then(|effect| effect.write_range.clone());
            let bytes = expected
                .iter()
                .find(|(candidate, _)| *candidate == range)
                .map(|(_, bytes)| *bytes)
                .ok_or_else(|| io::Error::other(format!("unexpected write range\n{case:#?}")))?;
            assert!(expected.remove(&(range, bytes)));
            assert_recovered_bytes(case, &name, bytes);
        }
        assert!(expected.is_empty(), "{expected:?}");
    }

    tree.sync_file(&file)?;
    let confirmed = only_final_case(&tree)?;
    assert_recovered_bytes(&confirmed, &name, b"aXYZe");
    Ok(())
}

#[test]
fn unflushed_overlapping_writes_can_survive_out_of_order() -> TestResult {
    let tree = SimTree::new();
    let name = EntryName::new("file")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"abc")?, 3);
    sync_file_and_parent(&tree, &file, tree.root())?;
    assert_eq!(tree.write_at(&file, 1, b"X")?, 1);
    assert_eq!(tree.write_at(&file, 0, b"YYY")?, 3);

    let cases = enumerate(&tree, SEED, Profile::Linux)?;
    let reversed = cases
        .iter()
        .filter(|case| case.point.call == 5 && case.point.write_prefix.is_none())
        .find(|case| {
            case.persisted
                .iter()
                .filter(|effect| effect.call >= 4)
                .map(|effect| (effect.call, effect.write_range.clone()))
                .eq([(5, Some(0..3)), (4, Some(0..1))])
        })
        .ok_or_else(|| io::Error::other("missing reversed write order"))?;
    assert_recovered_bytes(reversed, &name, b"YXY");
    Ok(())
}

#[test]
fn file_flush_prevents_reordering_of_overlapping_writes() -> TestResult {
    let tree = SimTree::new();
    let name = EntryName::new("file")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"abc")?, 3);
    sync_file_and_parent(&tree, &file, tree.root())?;
    assert_eq!(tree.write_at(&file, 1, b"X")?, 1);
    tree.sync_file(&file)?;
    assert_eq!(tree.write_at(&file, 0, b"YYY")?, 3);

    let cases = enumerate(&tree, SEED, Profile::Linux)?;
    let mut expected = HashSet::from([
        b"aXc".as_slice(),
        b"YXc",
        b"YYc",
        b"YYY",
        b"aYc",
        b"aYY",
        b"aXY",
    ]);
    for case in cases
        .iter()
        .filter(|case| case.point.call == 6 && case.point.write_prefix.is_none())
    {
        let recovered = case.restart();
        let bytes = read_contents(&recovered, recovered.root(), &name)?;
        assert!(expected.remove(bytes.as_slice()), "{bytes:?}\n{case:#?}");
    }
    assert!(expected.is_empty(), "{expected:?}");
    Ok(())
}

#[test]
fn small_content_outcomes_cross_every_name_prefix() -> TestResult {
    let tree = SimTree::new();
    let name = EntryName::new("file")?;
    let file = tree.create_file(tree.root(), &name)?;
    assert_eq!(tree.write_at(&file, 0, b"a")?, 1);
    assert_eq!(tree.write_at(&file, 0, b"b")?, 1);
    tree.set_unix_mode(&file, 0o640)?;

    let orders: &[&[usize]] = &[
        &[],
        &[1],
        &[2],
        &[3],
        &[1, 2],
        &[1, 3],
        &[2, 1],
        &[2, 3],
        &[3, 1],
        &[3, 2],
        &[1, 2, 3],
        &[1, 3, 2],
        &[2, 1, 3],
        &[2, 3, 1],
        &[3, 1, 2],
        &[3, 2, 1],
    ];
    let cases = enumerate(&tree, SEED, Profile::Linux)?;
    for prefix in 0..=1 {
        let mut expected: HashSet<_> = orders.iter().copied().collect();
        for case in cases
            .iter()
            .filter(|case| case.point.call == 3 && case.name_prefix == prefix)
        {
            let calls: Vec<_> = case
                .persisted
                .iter()
                .filter(|effect| effect.call != 0)
                .map(|effect| effect.call)
                .collect();
            assert!(expected.remove(calls.as_slice()), "{case:#?}");
            if prefix == 0 {
                assert!(case.visible.is_empty(), "{case:#?}");
            } else {
                let bytes: &[u8] = match calls.iter().rev().copied().find(|&call| call != 3) {
                    Some(1) => b"a",
                    Some(2) => b"b",
                    _ => b"",
                };
                assert_recovered_bytes(case, &name, bytes);
                let recovered = case.restart();
                let mode = if calls.contains(&3) { 0o640 } else { 0o600 };
                assert_eq!(
                    recovered.entry_metadata(recovered.root(), &name)?.unix_mode,
                    Some(mode),
                    "{case:#?}",
                );
            }
        }
        assert!(expected.is_empty(), "{expected:?}");
    }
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

    let named = crash_at_end(&tree)?;
    assert_eq!(named.name_prefix, 2, "{named:#?}");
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
    let case = crash_at_end(&tree)?;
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

    let case = only_final_case(&tree)?;
    let recovered = case.restart();
    for dir in ["source", "target"] {
        let dir = recovered.open_dir(recovered.root(), &EntryName::new(dir)?)?;
        assert!(recovered.read_dir(&dir)?.next().is_none(), "{case:#?}");
    }
    Ok(())
}

#[test]
fn directory_flush_pins_recreated_name_and_removes_the_source_name() -> TestResult {
    let tree = SimTree::new();
    let name = EntryName::new("x")?;
    let target = move_into_durable_directories(&tree, &name)?;
    tree.remove_file(&target, &name)?;
    let file = tree.create_file(&target, &name)?;
    let replacement = tree.file_metadata(file.as_ref())?.id;
    tree.sync_dir(&target)?;

    let case = only_final_case(&tree)?;
    let recovered = case.restart();
    let target = recovered.open_dir(recovered.root(), &EntryName::new("target")?)?;
    assert_eq!(
        recovered.entry_metadata(&target, &name)?.id,
        replacement,
        "{case:#?}",
    );
    let source = recovered.open_dir(recovered.root(), &EntryName::new("source")?)?;
    assert_kind(
        recovered.entry_metadata(&source, &name),
        ErrorKind::NotFound,
    );
    Ok(())
}

#[test]
fn confirmed_move_preserves_checked_replacement_unlinks() -> TestResult {
    for replacement_count in 1..=3 {
        check_confirmed_replacement_move(replacement_count)?;
    }
    Ok(())
}

fn check_confirmed_replacement_move(replacement_count: usize) -> TestResult {
    let tree = SimTree::new();
    let source_name = EntryName::new("source")?;
    let target_name = EntryName::new("target")?;
    let live_name = EntryName::new("live")?;
    let final_name = EntryName::new("final")?;
    tree.create_dir(tree.root(), &source_name)?;
    tree.create_dir(tree.root(), &target_name)?;
    let source = tree.open_dir(tree.root(), &source_name)?;
    let target = tree.open_dir(tree.root(), &target_name)?;
    let mut live = tree.create_file(&source, &live_name)?;
    let mut staged = Vec::new();
    for index in 0..replacement_count {
        let name = EntryName::new(format!("staged-{index}"))?;
        let file = tree.create_file(&source, &name)?;
        staged.push((name, file));
    }
    tree.sync_dir(&source)?;
    tree.sync_dir(&target)?;
    tree.sync_dir(tree.root())?;
    let mut displaced = HashSet::new();
    for (name, file) in staged {
        displaced.insert(tree.file_metadata(live.as_ref())?.id);
        tree.replace_file(
            &source,
            &name,
            file.as_ref(),
            &live_name,
            Some(live.as_ref()),
        )?;
        live = file;
    }
    let final_id = tree.file_metadata(live.as_ref())?.id;
    let (binding, _) = tree.bind_move_source(&source, &live_name)?;
    tree.move_no_replace(&binding, &target, &final_name)?;
    tree.sync_dir(&target)?;

    let case = only_final_case(&tree)?;
    let recovered = case.restart();
    let source = recovered.open_dir(recovered.root(), &source_name)?;
    let target = recovered.open_dir(recovered.root(), &target_name)?;
    assert_eq!(
        recovered.entry_metadata(&target, &final_name)?.id,
        final_id,
        "{case:#?}",
    );
    assert!(recovered.read_dir(&source)?.next().is_none(), "{case:#?}");
    assert!(
        case.visible
            .iter()
            .all(|entry| !displaced.contains(&entry.metadata.id)),
        "{case:#?}",
    );
    Ok(())
}

fn assert_namespace_prefixes(
    cases: &[CrashCase],
    call: usize,
    first: usize,
    last: usize,
    paths_by_prefix: &[&[&str]],
) {
    let at_call: Vec<_> = cases
        .iter()
        .filter(|case| case.point.call == call)
        .collect();
    assert_eq!(at_call.len(), last - first + 1, "{at_call:#?}");
    for (case, prefix) in at_call.into_iter().zip(first..=last) {
        assert_eq!(case.name_prefix, prefix, "{case:#?}");
        assert!(
            paths_by_prefix.get(prefix).is_some_and(|expected| {
                case.visible
                    .iter()
                    .map(|entry| entry.path.as_path())
                    .eq(expected.iter().copied().map(Path::new))
            }),
            "{case:#?}",
        );
    }
}

#[test]
fn journal_prefixes_respect_only_affected_directory_flushes() -> TestResult {
    let setup = SimTree::new();
    let left = EntryName::new("left")?;
    let right = EntryName::new("right")?;
    setup.create_dir(setup.root(), &left)?;
    setup.create_dir(setup.root(), &right)?;
    setup.sync_dir(setup.root())?;
    let tree = crash_at_end(&setup)?.restart();
    let left = tree.open_dir(tree.root(), &left)?;
    let right = tree.open_dir(tree.root(), &right)?;
    let a = EntryName::new("a")?;
    let b = EntryName::new("b")?;
    tree.create_dir(&left, &a)?;
    tree.create_symlink(&right, &b, PathBuf::from("target"))?;
    drop(tree.create_file(&left, &EntryName::new("c")?)?);
    tree.sync_dir(&right)?;
    tree.create_dir(&right, &EntryName::new("d")?)?;
    tree.sync_dir(tree.root())?;
    tree.remove_file(&right, &b)?;
    tree.remove_dir(&left, &a)?;
    tree.sync_dir(&left)?;
    tree.sync_dir(&right)?;

    let paths_by_prefix: &[&[&str]] = &[
        &["left", "right"],
        &["left", "left/a", "right"],
        &["left", "left/a", "right", "right/b"],
        &["left", "left/a", "left/c", "right", "right/b"],
        &["left", "left/a", "left/c", "right", "right/b", "right/d"],
        &["left", "left/a", "left/c", "right", "right/d"],
        &["left", "left/c", "right", "right/d"],
    ];
    let linux = enumerate(&tree, SEED, Profile::Linux)?;
    let windows = enumerate(&tree, SEED, Profile::WindowsWeakNames)?;
    for (call, (linux_first, last)) in [
        (0, 1),
        (0, 2),
        (0, 3),
        (2, 3),
        (2, 4),
        (2, 4),
        (2, 5),
        (2, 6),
        (6, 6),
        (6, 6),
    ]
    .into_iter()
    .enumerate()
    {
        assert_namespace_prefixes(&linux, call, linux_first, last, paths_by_prefix);
        assert_namespace_prefixes(&windows, call, 0, last, paths_by_prefix);
    }
    Ok(())
}

#[test]
fn replacement_over_existing_recovers_exact_journal_prefixes() -> TestResult {
    let tree = SimTree::new();
    let root = tree.root();
    let live_name = EntryName::new("live")?;
    let staged_name = EntryName::new("staged")?;
    let live = tree.create_file(root, &live_name)?;
    tree.sync_dir(root)?;
    let staged = tree.create_file(root, &staged_name)?;
    tree.replace_file(
        root,
        &staged_name,
        staged.as_ref(),
        &live_name,
        Some(live.as_ref()),
    )?;
    let live_id = tree.file_metadata(live.as_ref())?.id;
    let staged_id = tree.file_metadata(staged.as_ref())?.id;

    let paths_by_prefix: &[&[&str]] = &[&[], &["live"], &["live", "staged"], &["live"]];
    for (profile, first) in [(Profile::Linux, 1), (Profile::WindowsWeakNames, 0)] {
        let cases = enumerate(&tree, SEED, profile)?;
        assert_namespace_prefixes(&cases, 3, first, 3, paths_by_prefix);
        for case in cases.iter().filter(|case| case.point.call == 3) {
            for entry in &case.visible {
                let id = if case.name_prefix == 3 || entry.path.as_path() == Path::new("staged") {
                    staged_id
                } else {
                    live_id
                };
                assert_eq!(entry.metadata.id, id, "{case:#?}");
            }
        }
    }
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

    let paths_by_prefix: &[&[&str]] = &[&[], &["a"], &["a", "a/b"], &["a", "b"], &["b", "b/a"]];
    for (profile, before_flush, after_flush) in
        [(Profile::Linux, 2, 4), (Profile::WindowsWeakNames, 0, 0)]
    {
        report_model(profile);
        let cases = enumerate(&tree, SEED, profile)?;
        assert_namespace_prefixes(&cases, 5, before_flush, 3, paths_by_prefix);
        assert_namespace_prefixes(&cases, 6, before_flush, 4, paths_by_prefix);
        assert_namespace_prefixes(&cases, 7, after_flush, 4, paths_by_prefix);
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

    let case = crash_at_end(&tree)?;
    let recovered = case.restart();
    let metadata = recovered.entry_metadata(recovered.root(), &name);
    assert!(
        matches!(metadata, Ok(metadata) if metadata.unix_mode == Some(0o640)),
        "{metadata:?}\n{case:#?}",
    );
    Ok(())
}
