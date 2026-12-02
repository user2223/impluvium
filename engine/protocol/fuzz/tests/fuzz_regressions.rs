// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Every saved case under `regressions/` must run cleanly. A finding becomes
//! a small case file there, so it stays closed.

use impluvium_protocol_fuzz::{
    case::Case,
    corpus,
    driver::{self, Budget},
};

#[test]
fn saved_cases_replay_cleanly_and_give_their_expected_decision() {
    let files = corpus::load_files(&corpus::regressions_dir()).expect("case files");
    assert!(!files.is_empty(), "the regression directory holds no cases");
    let expectations = files.iter().filter(|file| file.expect.is_some()).count();
    for file in &files {
        if let Err(message) = driver::check_case_file(file, &Budget::start_run()) {
            panic!("{}: {message}", file.target);
        }
    }
    assert!(
        expectations >= 7,
        "only {expectations} cases state a decision"
    );
}

#[test]
fn a_replay_reports_a_wrong_decision_and_a_recorded_budget_breach() {
    let text = std::fs::read_to_string(
        corpus::regressions_dir().join("precheck_binary-duplicate-envelope-field.case"),
    )
    .unwrap();
    let mut file = Case::parse_file(&text).unwrap();
    assert_eq!(driver::check_case_file(&file, &Budget::start_run()), Ok(()));
    file.expect = Some("accept".to_owned());
    let wrong = driver::check_case_file(&file, &Budget::start_run()).unwrap_err();
    assert!(wrong.contains("expected accept"), "{wrong}");
    // A case file keeps the budgets it was recorded under: no process fits in zero MiB.
    if driver::rss_mib().is_some() {
        let recorded = format!("{text}max_rss_mib: 0\n");
        let file = Case::parse_file(&recorded).unwrap();
        let failure = driver::check_case_file(&file, &Budget::start_run()).unwrap_err();
        assert!(failure.starts_with("memory"), "{failure}");
    }
}

#[test]
fn case_files_are_small_and_named_for_their_target() {
    let mut count = 0;
    for entry in std::fs::read_dir(corpus::regressions_dir()).expect("directory") {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "case") {
            let size = std::fs::metadata(&path).unwrap().len();
            assert!(size <= 140_000, "{} is {size} bytes", path.display());
            let text = std::fs::read_to_string(&path).unwrap();
            let (target, _) = impluvium_protocol_fuzz::case::Case::parse(&text).unwrap();
            let file = path.file_name().unwrap().to_str().unwrap();
            assert!(
                file.starts_with(&target),
                "{file} does not start with {target}"
            );
            count += 1;
        }
    }
    assert!(count > 0);
}
