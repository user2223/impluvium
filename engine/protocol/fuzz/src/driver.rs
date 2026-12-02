// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! The run loop and its budgets. A run first executes every seed unchanged,
//! then a fixed number of mutated inputs. Each mutated execution draws only
//! from `(seed, target, iteration)`, so one iteration can be replayed alone.
//! Time, per-execution time and resident memory are bounded; exceeding a
//! bound is a finding like a panic or a broken invariant.

use crate::{
    case::{Case, CaseFile, Input, Limits, digest},
    corpus, generate, mutate,
    rng::{Rng, name_id},
    targets::{self, Target},
};
use impluvium_protocol::limits::MessageKind;
use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_FINDINGS: usize = 20;

#[derive(Clone, Debug)]
pub struct Budget {
    /// Mutated executions per target, divided by the target's cost.
    pub iterations: u64,
    /// Run every seed unchanged first. Off, a run replays only the iterations asked for.
    pub seed_pass: bool,
    /// Wall-clock limit of one target's run; reaching it ends the run without a finding.
    pub max_time: Duration,
    pub max_input: usize,
    /// One execution slower than this is a finding.
    pub max_exec: Duration,
    /// Resident memory above this is a finding (Linux only).
    pub max_rss_mib: u64,
    /// A file that receives the case about to run, before each execution. A run
    /// that hangs or is killed leaves its active case there, as a case file.
    pub journal: Option<PathBuf>,
}

impl Budget {
    /// The blocking start run: small, fixed and well inside the job's limits.
    pub fn start_run() -> Self {
        Self {
            iterations: 1_500,
            seed_pass: true,
            max_time: Duration::from_secs(90),
            max_input: corpus::MAX_INPUT,
            max_exec: Duration::from_secs(10),
            max_rss_mib: 1_024,
            journal: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Panic,
    Invariant,
    Slow,
    Memory,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Panic => "panic",
            Kind::Invariant => "invariant",
            Kind::Slow => "slow",
            Kind::Memory => "memory",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    /// The seed at this position of the target's seed list, unchanged.
    Seed(usize),
    /// The mutated execution with this iteration number.
    Iteration(u64),
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub target: &'static str,
    pub origin: Origin,
    pub kind: Kind,
    pub message: String,
    pub case: Case,
    /// The budgets of the run; written to the case file of a budget finding.
    pub limits: Limits,
}

#[derive(Debug, Default)]
pub struct Report {
    pub seeds: usize,
    pub executions: u64,
    pub findings: Vec<Finding>,
    pub stopped_by_time: bool,
}

/// Current resident memory in MiB, where the platform tells.
pub fn rss_mib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic without text".to_owned())
}

fn classify(outcome: std::thread::Result<Result<(), String>>) -> Result<(), (Kind, String)> {
    match outcome {
        Err(payload) => Err((Kind::Panic, panic_text(payload.as_ref()))),
        Ok(Err(message)) => Err((Kind::Invariant, message)),
        Ok(Ok(())) => Ok(()),
    }
}

/// Run one case; a panic or a broken invariant is the error.
pub fn execute(target: &Target, case: &Case) -> Result<(), (Kind, String)> {
    classify(catch_unwind(AssertUnwindSafe(|| (target.run)(case))))
}

/// Run one case on a worker thread and wait for it at most `max_exec`. A target
/// that never returns is reported as slow instead of hanging the caller; its
/// worker is abandoned, so the caller should end the run after such a result.
pub fn execute_bounded(
    target: &Target,
    case: &Case,
    max_exec: Duration,
) -> Result<(), (Kind, String)> {
    let run = target.run;
    let owned = case.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let started = Instant::now();
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            let _ = sender.send(classify(catch_unwind(AssertUnwindSafe(|| run(&owned)))));
        })
        .map_err(|e| (Kind::Invariant, format!("cannot start a worker: {e}")))?;
    match receiver.recv_timeout(max_exec) {
        Ok(outcome) => {
            outcome?;
            let elapsed = started.elapsed();
            if elapsed > max_exec {
                return Err((Kind::Slow, format!("{elapsed:?} exceeds {max_exec:?}")));
            }
            Ok(())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err((
            Kind::Slow,
            format!("no result within {max_exec:?}; the execution was abandoned"),
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err((Kind::Panic, "the worker ended without a result".to_owned()))
        }
    }
}

fn memory_over(budget: &Budget) -> Option<String> {
    let used = rss_mib()?;
    (used > budget.max_rss_mib)
        .then(|| format!("{used} MiB resident exceeds {} MiB", budget.max_rss_mib))
}

/// Run one case under the time and memory bounds, as the regression replay does.
pub fn replay(target: &Target, case: &Case, budget: &Budget) -> Result<(), (Kind, String)> {
    execute_bounded(target, case, budget.max_exec)?;
    match memory_over(budget) {
        Some(message) => Err((Kind::Memory, message)),
        None => Ok(()),
    }
}

/// Replay a case file: under the budgets it was recorded with (else `budget`),
/// and against its `expect:` decision. The test and the command line share it.
pub fn check_case_file(file: &CaseFile, budget: &Budget) -> Result<(), String> {
    let target =
        targets::find(&file.target).ok_or_else(|| format!("unknown target {}", file.target))?;
    let mut budget = budget.clone();
    if let Some(ms) = file.limits.max_exec_ms {
        budget.max_exec = Duration::from_millis(ms);
    }
    if let Some(mib) = file.limits.max_rss_mib {
        budget.max_rss_mib = mib;
    }
    replay(target, &file.case, &budget)
        .map_err(|(kind, message)| format!("{} {message}", kind.name()))?;
    if let Some(expected) = &file.expect {
        let observed = targets::observed(&file.target, &file.case)
            .ok_or_else(|| format!("{} has no decision to expect", file.target))?;
        if &observed != expected {
            return Err(format!("expected {expected}, observed {observed}"));
        }
    }
    Ok(())
}

/// The input of one mutated execution.
pub fn mutated_case(rng: &mut Rng, seeds: &[Case], max_input: usize) -> Case {
    let mut case = rng.pick(seeds).clone();
    if matches!(case.input, Input::Binary | Input::Json) && rng.chance(6) {
        case.kind = *rng.pick(MessageKind::ALL);
        case.payload = if case.input == Input::Json {
            generate::json(rng, case.kind, 0)
        } else {
            generate::binary(rng, case.kind, 0)
        };
        if rng.chance(3) {
            case.variant = rng.byte();
        }
        if rng.chance(2) {
            case.payload.truncate(max_input);
            return case;
        }
    }
    mutate::mutate(rng, &mut case, seeds, max_input);
    case
}

/// The mutated executions a run of this target plans: the budget divided by the
/// target's cost, at least one unless the budget is zero.
pub fn planned_iterations(target: &Target, budget: &Budget) -> u64 {
    if budget.iterations == 0 {
        0
    } else {
        (budget.iterations / target.cost.max(1)).max(1)
    }
}

/// Run one target over the given seeds. `start` is the first iteration number.
pub fn run_target(
    target: &Target,
    all_seeds: &[Case],
    seed: u64,
    start: u64,
    budget: &Budget,
) -> Report {
    let seeds = corpus::for_target(target, all_seeds);
    let mut report = Report {
        seeds: seeds.len(),
        ..Report::default()
    };
    if seeds.is_empty() {
        return report;
    }
    let stream = name_id(target.name);
    let iterations = planned_iterations(target, budget);
    let began = Instant::now();
    let seed_steps = if budget.seed_pass {
        seeds.len() as u64
    } else {
        0
    };
    let total = seed_steps.saturating_add(iterations);
    let limits = Limits {
        max_exec_ms: Some(budget.max_exec.as_millis() as u64),
        max_rss_mib: Some(budget.max_rss_mib),
    };
    for step in 0..total {
        if began.elapsed() >= budget.max_time {
            report.stopped_by_time = true;
            break;
        }
        let (origin, case) = if step < seed_steps {
            (Origin::Seed(step as usize), seeds[step as usize].clone())
        } else {
            let iteration = start.wrapping_add(step - seed_steps);
            let mut rng = Rng::for_execution(seed, stream, iteration);
            (
                Origin::Iteration(iteration),
                mutated_case(&mut rng, &seeds, budget.max_input),
            )
        };
        if let Some(journal) = &budget.journal {
            let _ = std::fs::write(
                journal,
                format!("# {origin:?}\n{}", case.to_text(target.name)),
            );
        }
        let outcome = execute_bounded(target, &case, budget.max_exec);
        report.executions += 1;
        let mut found = |kind: Kind, message: String| {
            report.findings.push(Finding {
                target: target.name,
                origin,
                kind,
                message,
                case: case.clone(),
                limits,
            });
        };
        let mut stop = false;
        if let Err((kind, message)) = outcome {
            // An abandoned worker may still be running; the run ends here.
            stop = kind == Kind::Slow && message.contains("abandoned");
            found(kind, message);
        }
        if let Some(message) = memory_over(budget) {
            found(Kind::Memory, message);
            stop = true;
        }
        if stop || report.findings.len() >= MAX_FINDINGS {
            break;
        }
        // The deadline counts after the last execution too.
        if began.elapsed() >= budget.max_time {
            report.stopped_by_time = true;
            break;
        }
    }
    report
}

/// Write a finding as a small case file; returns its path. The name carries the
/// complete identity of the case (class, message, variant and bytes), and a file
/// that already holds a different case is never overwritten.
pub fn save(dir: &Path, finding: &Finding) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let case = &finding.case;
    let mut identity = Vec::new();
    identity.extend_from_slice(case.input.name().as_bytes());
    identity.push(0);
    identity.extend_from_slice(case.kind.name().as_bytes());
    identity.push(0);
    identity.push(case.variant);
    identity.extend_from_slice(&case.payload);
    let summary: String = finding
        .message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    let body = case.to_text(finding.target);
    // Budget findings keep the budgets they exceeded, so replay enforces the same.
    let budgets = match finding.kind {
        Kind::Slow | Kind::Memory => format!(
            "max_exec_ms: {}\nmax_rss_mib: {}\n",
            finding.limits.max_exec_ms.unwrap_or(0),
            finding.limits.max_rss_mib.unwrap_or(0)
        ),
        _ => String::new(),
    };
    let text = format!(
        "# finding: {} ({:?}) {summary}\n{body}{budgets}",
        finding.kind.name(),
        finding.origin
    );
    let stem = format!("{}-{:016x}", finding.target, digest(&identity));
    for attempt in 0.. {
        let name = if attempt == 0 {
            format!("{stem}.case")
        } else {
            format!("{stem}-{attempt}.case")
        };
        let path = dir.join(name);
        match std::fs::read_to_string(&path) {
            Err(_) => {
                std::fs::write(&path, text)?;
                return Ok(path);
            }
            Ok(existing) if existing.ends_with(&format!("{body}{budgets}")) => return Ok(path),
            Ok(_) => {}
        }
    }
    unreachable!("the attempt counter does not end")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeds() -> Vec<Case> {
        vec![Case::new(
            Input::Text,
            MessageKind::Envelope,
            0,
            b"a/b".to_vec(),
        )]
    }

    #[test]
    fn broken_invariants_and_panics_become_findings() {
        let failing = Target {
            name: "probe_fail",
            inputs: &[Input::Text],
            run: |_| Err("broken".to_owned()),
            cost: 1,
        };
        let report = run_target(&failing, &seeds(), 1, 0, &Budget::start_run());
        assert_eq!(report.findings[0].kind, Kind::Invariant);
        assert_eq!(report.findings[0].origin, Origin::Seed(0));
        assert_eq!(report.findings.len(), MAX_FINDINGS);
        let panicking = Target {
            name: "probe_panic",
            inputs: &[Input::Text],
            run: |case| {
                assert!(case.payload.len() < 2, "too long");
                Ok(())
            },
            cost: 1,
        };
        let report = run_target(&panicking, &seeds(), 1, 0, &Budget::start_run());
        assert_eq!(report.findings[0].kind, Kind::Panic);
        assert!(report.findings[0].message.contains("too long"));
    }

    #[test]
    fn one_iteration_replays_alone() {
        let all = seeds();
        let target = crate::targets::find("text_validators").unwrap();
        let mine = corpus::for_target(target, &all);
        let make = |iteration: u64| {
            let mut rng = Rng::for_execution(7, name_id(target.name), iteration);
            mutated_case(&mut rng, &mine, corpus::MAX_INPUT)
        };
        let cases: Vec<Case> = (0..20).map(make).collect();
        assert_eq!(cases[13], make(13));
        assert!(cases.iter().any(|case| *case != mine[0]));
    }

    #[test]
    fn the_time_bound_ends_a_run_without_a_finding() {
        let slow = Target {
            name: "probe_slow",
            inputs: &[Input::Text],
            run: |_| {
                std::thread::sleep(Duration::from_millis(20));
                Ok(())
            },
            cost: 1,
        };
        let budget = Budget {
            max_time: Duration::from_millis(60),
            iterations: 100_000,
            ..Budget::start_run()
        };
        let report = run_target(&slow, &seeds(), 1, 0, &budget);
        assert!(report.stopped_by_time && report.findings.is_empty());
        assert!(report.executions < 100);
    }

    #[test]
    fn the_deadline_counts_after_the_last_execution() {
        let slow = Target {
            name: "probe_last",
            inputs: &[Input::Text],
            run: |_| {
                std::thread::sleep(Duration::from_millis(60));
                Ok(())
            },
            cost: 1,
        };
        let budget = Budget {
            max_time: Duration::from_millis(30),
            iterations: 0,
            ..Budget::start_run()
        };
        let report = run_target(&slow, &seeds(), 1, 0, &budget);
        assert_eq!(report.executions, 1);
        assert!(report.stopped_by_time);
    }

    #[test]
    fn a_huge_iteration_count_still_executes() {
        let quick = Target {
            name: "probe_quick",
            inputs: &[Input::Text],
            run: |_| Ok(()),
            cost: 1,
        };
        let budget = Budget {
            max_time: Duration::from_millis(100),
            iterations: u64::MAX,
            seed_pass: false,
            ..Budget::start_run()
        };
        let report = run_target(&quick, &seeds(), 1, 5, &budget);
        assert!(report.executions > 0 && report.stopped_by_time);
    }

    #[test]
    fn a_target_that_never_returns_is_reported_not_waited_for() {
        let hung = Target {
            name: "probe_hung",
            inputs: &[Input::Text],
            run: |_| {
                std::thread::sleep(Duration::from_secs(3));
                Ok(())
            },
            cost: 1,
        };
        let budget = Budget {
            max_exec: Duration::from_millis(100),
            ..Budget::start_run()
        };
        let started = Instant::now();
        let (kind, _) = replay(&hung, &seeds()[0], &budget).unwrap_err();
        assert_eq!(kind, Kind::Slow);
        let report = run_target(&hung, &seeds(), 1, 0, &budget);
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.executions, 1);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
