// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(target_os = "linux")]

use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::symlink, net::UnixListener},
    path::{Path, PathBuf},
    process::{self, Command},
    time::{Duration, UNIX_EPOCH},
};

use impluvium_builder::{
    InputEntry, InputKind, Inventory, InventoryError, MAX_REPORTED_REJECTIONS, Profile,
    ReadErrorKind, RejectionReason,
};
use impluvium_platform::tree::{RealTree, Tree};
use impluvium_protocol::decode::Reason;

// Reuse the protocol corpus reader and its checks for pinned recipes.
#[allow(
    dead_code,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]
#[path = "../../protocol/tests/support/corpus.rs"]
mod corpus;
#[path = "support/layer_build.rs"]
mod layer_build;
#[path = "support/manifest_build.rs"]
mod manifest_build;
#[path = "support/mutations.rs"]
mod mutations;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> io::Result<Self> {
        for attempt in 0..100 {
            let path = env::temp_dir().join(format!("impluvium-input-{}-{attempt}", process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    fn file(&self, path: &str, data: &[u8]) -> io::Result<()> {
        let path = self.0.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, data)
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn blocked<T: Tree + ?Sized>(tree: &T, profile: Profile) -> Result<InventoryError, io::Error> {
    blocked_result(Inventory::scan(tree, profile))
}

fn blocked_result(result: Result<Inventory, InventoryError>) -> Result<InventoryError, io::Error> {
    result
        .err()
        .ok_or_else(|| io::Error::other("expected a blocked inventory"))
}

fn has_source_change(report: &InventoryError, path: &str) -> bool {
    report.rejections().iter().any(|rejection| {
        rejection.path == Path::new(path)
            && matches!(rejection.reason, RejectionReason::SourceChanged)
    })
}

fn has_path_reason(report: &InventoryError, path: &str, reason: Reason) -> bool {
    report.rejections().iter().any(|rejection| {
        rejection.path == Path::new(path)
            && matches!(&rejection.reason, RejectionReason::InvalidPath(diagnostic)
                | RejectionReason::UnsafeLink(diagnostic) if diagnostic.reason == reason)
    })
}

#[test]
fn nested_inventory_is_sorted_by_path_bytes() -> TestResult {
    let root = TestRoot::new()?;
    root.file("a/nested/z", b"one")?;
    root.file("é", b"two")?;
    root.file("a-", b"three")?;
    fs::create_dir(root.0.join("a/empty"))?;
    root.file("Z", b"")?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    let mut bytes = Vec::new();
    scan.read_file("a/nested/z", &mut [0; 2], |part| bytes.write_all(part))?;
    assert_eq!(bytes, b"one");
    scan.read_file("Z", &mut [0; 2], |_| {
        Err(io::Error::other("unexpected bytes"))
    })?;
    let inventory = scan.finish()?;
    let paths: Vec<_> = inventory.entries().iter().map(InputEntry::path).collect();
    assert_eq!(
        paths,
        ["Z", "a", "a-", "a/empty", "a/nested", "a/nested/z", "é"]
    );
    assert!(
        inventory
            .entries()
            .iter()
            .any(|entry| { entry.path() == "a/empty" && entry.kind() == &InputKind::Directory })
    );
    Ok(())
}

#[test]
fn links_outside_the_root_are_rejected() -> TestResult {
    let root = TestRoot::new()?;
    let outside = TestRoot::new()?;
    outside.file("external-file", b"outside")?;
    symlink(&outside.0, root.0.join("absolute"))?;
    let name = outside
        .0
        .file_name()
        .ok_or_else(|| io::Error::other("missing fixture name"))?;
    symlink(Path::new("..").join(name), root.0.join("relative"))?;
    let tree = RealTree::open(&root.0)?;
    for profile in profiles() {
        let report = blocked(&tree, profile)?;
        assert_eq!(report.rejections().len(), 2);
        assert!(has_path_reason(&report, "absolute", Reason::path_absolute));
        assert!(has_path_reason(&report, "relative", Reason::symlink_escape));
    }
    Ok(())
}

#[test]
fn protocol_symlink_cases_and_windows_variants() -> TestResult {
    let root = TestRoot::new()?;
    root.file("a/b/ordinary", b"inside")?;
    symlink("../../x", root.0.join("a/b/l"))?;
    symlink(".", root.0.join("l"))?;
    symlink("target", root.0.join("link"))?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    let result = scan.read_file("l", &mut [0; 4], |_| {
        Err(io::Error::other("unexpected bytes"))
    });
    assert!(matches!(result, Err(error) if matches!(error.kind, ReadErrorKind::NotListedFile)));
    let base = scan.finish()?;
    let publication = Inventory::scan(&tree, Profile::WindowsPublication)?;
    for inventory in [&base, &publication] {
        let links: Vec<_> = inventory
            .entries()
            .iter()
            .filter_map(|entry| match entry.kind() {
                InputKind::Symlink { target } => Some((entry.path(), target.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            links,
            [("a/b/l", "../../x"), ("l", "."), ("link", "target")]
        );
        assert_eq!(inventory.entries().len(), 6);
    }
    assert!(base.entries().iter().all(|entry| entry.warning().is_none()));
    let warnings: Vec<_> = publication
        .entries()
        .iter()
        .filter_map(InputEntry::warning)
        .collect();
    assert_eq!(warnings.len(), 3);
    assert!(
        warnings
            .iter()
            .all(|warning| warning.reason == Reason::windows_symlink)
    );
    let report = blocked(&tree, Profile::WindowsInstallation)?;
    assert!(has_path_reason(
        &report,
        "a/b/l",
        Reason::unsupported_symlink
    ));
    assert!(has_path_reason(&report, "l", Reason::unsupported_symlink));
    assert!(has_path_reason(
        &report,
        "link",
        Reason::unsupported_symlink
    ));

    fs::remove_file(root.0.join("a/b/l"))?;
    fs::remove_file(root.0.join("l"))?;
    symlink("../../../x", root.0.join("a/b/l"))?;
    symlink("..", root.0.join("l"))?;
    for profile in profiles() {
        let report = blocked(&tree, profile)?;
        assert!(has_path_reason(&report, "a/b/l", Reason::symlink_escape));
        assert!(has_path_reason(&report, "l", Reason::symlink_escape));
    }
    Ok(())
}

#[test]
fn fifo_and_socket_block_the_inventory() -> TestResult {
    let root = TestRoot::new()?;
    let status = Command::new("mkfifo").arg(root.0.join("fifo")).status()?;
    assert!(status.success());
    let _socket = UnixListener::bind(root.0.join("socket"))?;
    root.file("valid", b"regular")?;
    let tree = RealTree::open(&root.0)?;
    let report = blocked(&tree, Profile::Base)?;
    assert_eq!(report.rejections().len(), 2);
    for path in ["fifo", "socket"] {
        assert!(report.rejections().iter().any(|rejection| {
            rejection.path == Path::new(path)
                && matches!(rejection.reason, RejectionReason::UnsupportedType)
        }));
    }
    Ok(())
}

#[test]
fn native_non_utf8_names_and_link_targets_are_rejected() -> TestResult {
    let root = TestRoot::new()?;
    let invalid = OsStr::from_bytes(b"bad-\xff");
    fs::write(root.0.join(invalid), b"regular")?;
    symlink(invalid, root.0.join("link"))?;
    let tree = RealTree::open(&root.0)?;
    let report = blocked(&tree, Profile::Base)?;
    assert_eq!(report.rejections().len(), 2);
    assert!(report.rejections().iter().any(|rejection| {
        rejection.path == Path::new(invalid)
            && matches!(rejection.reason, RejectionReason::NonUtf8Name)
    }));
    assert!(report.rejections().iter().any(|rejection| {
        rejection.path == Path::new("link")
            && matches!(rejection.reason, RejectionReason::NonUtf8LinkTarget)
    }));
    Ok(())
}

#[test]
fn append_and_truncate_after_listing_are_rejected_before_delivery() -> TestResult {
    let root = TestRoot::new()?;
    root.file("append", b"original")?;
    root.file("truncate", b"original")?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    fs::OpenOptions::new()
        .append(true)
        .open(root.0.join("append"))?
        .write_all(b"!")?;
    fs::OpenOptions::new()
        .write(true)
        .open(root.0.join("truncate"))?
        .set_len(2)?;
    for path in ["append", "truncate"] {
        let result = scan.read_file(path, &mut [0; 4], |_| {
            Err(io::Error::other("unexpected bytes"))
        });
        assert!(matches!(result, Err(error) if matches!(error.kind, ReadErrorKind::SourceChanged)));
    }
    Ok(())
}

#[test]
fn append_and_truncate_during_reads_are_rejected() -> TestResult {
    let root = TestRoot::new()?;
    root.file("append", b"12345678")?;
    root.file("truncate", b"12345678")?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    for path in ["append", "truncate"] {
        let mut output = Vec::new();
        let writer = fs::OpenOptions::new().write(true).open(root.0.join(path))?;
        let result = scan.read_file(path, &mut [0; 4], |part| {
            if output.is_empty() {
                if path == "append" {
                    writer.set_len(9)?;
                } else {
                    writer.set_len(4)?;
                }
            }
            output.write_all(part)
        });
        assert!(matches!(result, Err(error) if matches!(error.kind, ReadErrorKind::SourceChanged)));
        let expected: &[u8] = if path == "append" {
            b"12345678"
        } else {
            b"1234"
        };
        assert_eq!(output, expected);
    }
    Ok(())
}

#[test]
fn a_replaced_file_with_the_same_length_is_rejected() -> TestResult {
    let root = TestRoot::new()?;
    root.file("file", b"same length")?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    fs::rename(root.0.join("file"), root.0.join("original"))?;
    root.file("file", b"same length")?;
    let result = scan.read_file("file", &mut [0; 4], |_| {
        Err(io::Error::other("unexpected bytes"))
    });
    assert!(matches!(result, Err(error) if matches!(error.kind, ReadErrorKind::SourceChanged)));
    Ok(())
}

#[test]
fn modification_time_changes_before_and_during_reads_are_rejected() -> TestResult {
    let root = TestRoot::new()?;
    root.file("before", b"unchanged bytes")?;
    root.file("during", b"unchanged bytes")?;
    let before = fs::OpenOptions::new()
        .write(true)
        .open(root.0.join("before"))?;
    let during = fs::OpenOptions::new()
        .write(true)
        .open(root.0.join("during"))?;
    let original = UNIX_EPOCH + Duration::from_secs(1_000_000);
    let changed = original + Duration::from_secs(60);
    before.set_modified(original)?;
    during.set_modified(original)?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;

    before.set_modified(changed)?;
    let changed_before = scan.read_file("before", &mut [0; 4], |_| {
        Err(io::Error::other("unexpected bytes"))
    });
    let changed_during = scan.read_file("during", &mut [0; 4], |_| during.set_modified(changed));
    for result in [changed_before, changed_during] {
        assert!(matches!(result, Err(error) if matches!(error.kind, ReadErrorKind::SourceChanged)));
    }
    before.set_modified(original)?;
    during.set_modified(original)?;
    assert!(has_source_change(&blocked_result(scan.finish())?, "before"));

    let scan = Inventory::begin(&tree, Profile::Base)?;
    scan.read_file("during", &mut [0; 4], |_| Ok(()))?;
    during.set_modified(changed)?;
    assert!(has_source_change(&blocked_result(scan.finish())?, "during"));
    Ok(())
}

#[test]
fn hardlinks_are_independent_file_entries() -> TestResult {
    let root = TestRoot::new()?;
    root.file("first", b"payload")?;
    fs::hard_link(root.0.join("first"), root.0.join("second"))?;
    let tree = RealTree::open(&root.0)?;
    let scan = Inventory::begin(&tree, Profile::Base)?;
    let mut identities = Vec::new();
    for entry in scan.provisional_entries() {
        assert_eq!(entry.kind(), &InputKind::File);
        identities.push(entry.metadata().id);
        let mut data = Vec::new();
        scan.read_file(entry.path(), &mut [0; 2], |part| data.write_all(part))?;
        assert_eq!(data, b"payload");
    }
    assert!(
        identities
            .windows(2)
            .all(|pair| matches!(pair, [left, right] if left == right))
    );
    let inventory = scan.finish()?;
    let paths: Vec<_> = inventory.entries().iter().map(InputEntry::path).collect();
    assert_eq!(paths, ["first", "second"]);
    Ok(())
}

#[test]
fn windows_paths_use_protocol_component_and_ancestor_cases() -> TestResult {
    let cases: [(&[&str], &str, Reason); 6] = [
        (&["Nul.txt"], "Nul.txt", Reason::windows_reserved_name),
        (&["COM0"], "COM0", Reason::windows_reserved_name),
        (&["LPT¹.log"], "LPT¹.log", Reason::windows_reserved_name),
        (&["notes."], "notes.", Reason::windows_trailing_dot_or_space),
        (&["ab:c"], "ab:c", Reason::windows_forbidden_character),
        (&["A/x", "a/y"], "a", Reason::windows_case_collision),
    ];
    for (paths, rejected_path, reason) in cases {
        let root = TestRoot::new()?;
        for path in paths {
            root.file(path, b"")?;
        }
        let tree = RealTree::open(&root.0)?;
        Inventory::scan(&tree, Profile::Base)?;
        for profile in [Profile::WindowsPublication, Profile::WindowsInstallation] {
            assert!(has_path_reason(
                &blocked(&tree, profile)?,
                rejected_path,
                reason
            ));
        }
    }
    Ok(())
}

fn profiles() -> [Profile; 3] {
    [
        Profile::Base,
        Profile::WindowsPublication,
        Profile::WindowsInstallation,
    ]
}

#[test]
fn windows_collisions_use_the_protocol_unicode_cases() -> TestResult {
    for (left, right, collides) in [
        ("K", "k", true),
        ("K", "k", true),
        ("ς", "σ", true),
        ("ẞ", "ß", true),
        ("ı", "i", true),
        ("İ", "i", false),
        ("é", "e\u{301}", false),
        ("Ᲊ", "ᲊ", true),
    ] {
        let root = TestRoot::new()?;
        root.file(left, b"")?;
        root.file(right, b"")?;
        let tree = RealTree::open(&root.0)?;
        assert_eq!(Inventory::scan(&tree, Profile::Base)?.entries().len(), 2);
        for profile in [Profile::WindowsPublication, Profile::WindowsInstallation] {
            if collides {
                let report = blocked(&tree, profile)?;
                assert!(has_path_reason(
                    &report,
                    left.max(right),
                    Reason::windows_case_collision
                ));
            } else {
                assert_eq!(Inventory::scan(&tree, profile)?.entries().len(), 2);
            }
        }
    }
    Ok(())
}

#[test]
fn the_blocked_report_bounds_retained_reasons() -> TestResult {
    let root = TestRoot::new()?;
    let rejected = MAX_REPORTED_REJECTIONS + 3;
    for i in 0..rejected {
        root.file(&format!("trailing-{i}."), b"")?;
    }
    root.file("valid", b"")?;
    let tree = RealTree::open(&root.0)?;
    let report = blocked(&tree, Profile::WindowsPublication)?;
    assert_eq!(report.rejections().len(), MAX_REPORTED_REJECTIONS);
    assert_eq!(report.omitted(), 3);
    assert!(report.rejections().iter().all(|rejection| {
        matches!(&rejection.reason, RejectionReason::InvalidPath(diagnostic)
            if diagnostic.reason == Reason::windows_trailing_dot_or_space)
    }));
    Ok(())
}
