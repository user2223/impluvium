// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! The blocking start run: every target executes the whole seed corpus and a
//! fixed number of mutated inputs under fixed seeds and budgets. A finding
//! (panic, broken invariant, slow input, memory over budget) fails the test
//! and names the iteration that reproduces it.

use impluvium_protocol_fuzz::{
    corpus,
    driver::{self, Budget},
    targets,
};

/// Fixed so that a failing run is reproducible: `fuzz-run run --seed ...`.
const START_SEED: u64 = 0x1317_2026_1128;

fn start_run(name: &str) {
    let target = targets::find(name).expect("known target");
    let seeds = corpus::all_seeds(corpus::MAX_INPUT).expect("seed corpus");
    let report = driver::run_target(target, &seeds, START_SEED, 0, &Budget::start_run());
    let findings: Vec<String> = report
        .findings
        .iter()
        .map(|f| format!("{:?} {} {}", f.origin, f.kind.name(), f.message))
        .collect();
    assert!(
        findings.is_empty(),
        "{name} (seed {START_SEED}): {}",
        findings.join("\n")
    );
    assert!(report.seeds > 0, "{name} has no seeds");
    let budget = Budget::start_run();
    let planned = report.seeds as u64 + driver::planned_iterations(target, &budget);
    assert!(
        !report.stopped_by_time && report.executions == planned,
        "{name} ran {} of {planned} executions (stopped by time: {})",
        report.executions,
        report.stopped_by_time
    );
}

macro_rules! start_runs {
    ($($test:ident => $name:literal),* $(,)?) => {
        $(#[test]
        fn $test() {
            start_run($name);
        })*
    };
}

start_runs!(
    precheck_binary => "precheck_binary",
    precheck_json => "precheck_json",
    typed_binary => "typed_binary",
    typed_json => "typed_json",
    api_fields => "api_fields",
    connect_json => "connect_json",
    envelope_authenticate => "envelope_authenticate",
    signed_roundtrip => "signed_roundtrip",
    payload_validators => "payload_validators",
    text_validators => "text_validators",
);

#[test]
fn every_target_has_a_start_run() {
    // Keep this list and the macro above in step with the target table.
    assert_eq!(targets::TARGETS.len(), 10);
}
