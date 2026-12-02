// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Saved inputs and the decisions of the protected Rust input on them. The
//! independent reference reader reads the same files; see `differential/`.

use impluvium_protocol::limits::MessageKind;
use impluvium_protocol_fuzz::{
    case::{Case, Input, Limits},
    corpus, decision,
    driver::{self, Finding, Kind, Origin},
    export::{self, Options},
};
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("impluvium-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

#[test]
fn exported_inputs_give_reproducible_decisions() {
    let root = scratch("fuzz-differential-export");
    let options = Options {
        mutated: 25,
        ..Options::default()
    };
    let added = export::export(&root, &options).expect("export");
    assert!(added > 1_000, "only {added} files");
    assert_eq!(decision::saved_inputs(&root).unwrap().len(), added);
    let first = decision::dump(&root).expect("dump");
    assert_eq!(first, decision::dump(&root).unwrap());
    assert!(first.len() >= added);
    let mut accepted = 0;
    let mut rejected = 0;
    for line in &first {
        let value: serde_json::Value = serde_json::from_str(line).expect("json line");
        assert!(value["input"].is_string() && value["stage"].is_string());
        match value["accepted"].as_bool() {
            Some(true) => accepted += 1,
            Some(false) => {
                rejected += 1;
                assert!(value["reason"].is_string() && value["field"].is_string());
            }
            None => assert_eq!(value["skipped"], "too_large"),
        }
    }
    assert!(
        accepted > 0 && rejected > 0,
        "{accepted} accepted, {rejected} rejected"
    );
    // The same options write the same files again.
    assert_eq!(export::export(&root, &options).unwrap(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn findings_are_saved_as_replayable_case_files() {
    let dir = scratch("fuzz-findings");
    let finding = Finding {
        target: "text_validators",
        origin: Origin::Iteration(5),
        kind: Kind::Invariant,
        message: "line one\nline two".to_owned(),
        case: Case::new(Input::Text, MessageKind::Envelope, 0, b"a".to_vec()),
        limits: Limits::default(),
    };
    let path = driver::save(&dir, &finding).unwrap();
    let loaded = corpus::load_cases(&dir).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].0, "text_validators");
    assert_eq!(loaded[0].1, finding.case);
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .contains("line one line two")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn distinct_findings_with_equal_bytes_do_not_overwrite_each_other() {
    let dir = scratch("fuzz-distinct-findings");
    let make = |kind, input| Finding {
        target: "precheck_binary",
        origin: Origin::Seed(0),
        kind: Kind::Invariant,
        message: "same bytes".to_owned(),
        case: Case::new(input, kind, 0, Vec::new()),
        limits: Limits::default(),
    };
    let first = driver::save(&dir, &make(MessageKind::Envelope, Input::Binary)).unwrap();
    let second = driver::save(&dir, &make(MessageKind::Discovery, Input::Binary)).unwrap();
    let third = driver::save(&dir, &make(MessageKind::Envelope, Input::Json)).unwrap();
    assert!(first != second && first != third && second != third);
    assert_eq!(corpus::load_cases(&dir).unwrap().len(), 3);
    // Saving the same finding again reuses its file.
    assert_eq!(
        driver::save(&dir, &make(MessageKind::Envelope, Input::Binary)).unwrap(),
        first
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unreadable_class_directory_is_an_error_not_a_smaller_corpus() {
    let root = scratch("fuzz-unreadable");
    std::fs::create_dir_all(root.join("json/Discovery")).unwrap();
    std::fs::write(root.join("json/Discovery/a.bin"), b"{}").unwrap();
    assert_eq!(decision::saved_inputs(&root).unwrap().len(), 1);
    // A file where a class directory belongs cannot be listed.
    std::fs::write(root.join("binary"), b"not a directory").unwrap();
    assert!(decision::saved_inputs(&root).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}
