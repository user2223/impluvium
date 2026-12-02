// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Command line of the bounded fuzz runs.
//!
//! ```text
//! fuzz-run list
//! fuzz-run run [--target NAME]... [--seed N] [--iterations N] [--start N]
//!              [--max-seconds N] [--max-input BYTES] [--max-exec-ms N]
//!              [--max-rss-mib N] [--findings DIRECTORY] [--no-seeds] [--journal FILE]
//! fuzz-run replay CASE_FILE...
//! fuzz-run export DIRECTORY [--seed N] [--mutated N]
//! ```
//!
//! Exit status: 0 without findings, 1 with findings, 2 for a usage or input error.

use impluvium_protocol_fuzz::{
    case::Case,
    corpus,
    driver::{self, Budget},
    export,
    targets::{self, TARGETS},
};
use std::{path::PathBuf, process::ExitCode, time::Duration};

const DEFAULT_SEED: u64 = 0x1317_2026_1128;

struct Arguments {
    rest: Vec<String>,
}

impl Arguments {
    fn value<T: std::str::FromStr>(&mut self, flag: &str) -> Result<Option<T>, String> {
        let Some(position) = self.rest.iter().position(|argument| argument == flag) else {
            return Ok(None);
        };
        if position + 1 >= self.rest.len() {
            return Err(format!("{flag} needs a value"));
        }
        let text = self.rest.remove(position + 1);
        self.rest.remove(position);
        text.parse()
            .map(Some)
            .map_err(|_| format!("{flag}: invalid value {text}"))
    }

    fn values(&mut self, flag: &str) -> Vec<String> {
        let mut found = Vec::new();
        while let Some(position) = self.rest.iter().position(|argument| argument == flag) {
            if position + 1 >= self.rest.len() {
                break;
            }
            found.push(self.rest.remove(position + 1));
            self.rest.remove(position);
        }
        found
    }
}

fn run(mut arguments: Arguments) -> Result<bool, String> {
    let names = arguments.values("--target");
    let seed = arguments.value("--seed")?.unwrap_or(DEFAULT_SEED);
    let start = arguments.value("--start")?.unwrap_or(0);
    let mut budget = Budget::start_run();
    if let Some(value) = arguments.value("--iterations")? {
        budget.iterations = value;
    }
    if let Some(value) = arguments.value::<u64>("--max-seconds")? {
        budget.max_time = Duration::from_secs(value);
    }
    if let Some(value) = arguments.value("--max-input")? {
        budget.max_input = value;
    }
    if let Some(value) = arguments.value::<u64>("--max-exec-ms")? {
        budget.max_exec = Duration::from_millis(value);
    }
    if let Some(value) = arguments.value("--max-rss-mib")? {
        budget.max_rss_mib = value;
    }
    let findings_dir: Option<PathBuf> = arguments.value("--findings")?;
    budget.journal = arguments.value("--journal")?;
    if let Some(position) = arguments
        .rest
        .iter()
        .position(|argument| argument == "--no-seeds")
    {
        arguments.rest.remove(position);
        budget.seed_pass = false;
    }
    if let Some(extra) = arguments.rest.first() {
        return Err(format!("unexpected argument {extra}"));
    }
    let selected: Vec<_> = if names.is_empty() {
        TARGETS.iter().collect()
    } else {
        names
            .iter()
            .map(|name| targets::find(name).ok_or_else(|| format!("unknown target {name}")))
            .collect::<Result<Vec<_>, _>>()?
    };
    let seeds = corpus::all_seeds(budget.max_input)?;
    println!(
        "seed={seed} start={start} iterations={} max_input={} seeds={}",
        budget.iterations,
        budget.max_input,
        seeds.len()
    );
    let mut clean = true;
    for target in selected {
        let report = driver::run_target(target, &seeds, seed, start, &budget);
        println!(
            "target={} seeds={} executions={} findings={} stopped_by_time={}",
            target.name,
            report.seeds,
            report.executions,
            report.findings.len(),
            report.stopped_by_time
        );
        for finding in &report.findings {
            clean = false;
            let saved = match &findings_dir {
                Some(dir) => driver::save(dir, finding)
                    .map(|path| path.display().to_string())
                    .map_err(|e| e.to_string())?,
                None => "not saved".to_owned(),
            };
            println!(
                "FINDING target={} origin={:?} kind={} saved={saved}\n  {}",
                finding.target,
                finding.origin,
                finding.kind.name(),
                finding.message
            );
        }
    }
    Ok(clean)
}

fn replay(files: &[String]) -> Result<bool, String> {
    let budget = Budget::start_run();
    let mut clean = true;
    for file in files {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let parsed = Case::parse_file(&text).map_err(|e| format!("{file}: {e}"))?;
        match driver::check_case_file(&parsed, &budget) {
            Ok(()) => println!("ok {file}"),
            Err(message) => {
                clean = false;
                println!("FAILED {file}: {message}");
            }
        }
    }
    Ok(clean)
}

fn export_command(mut arguments: Arguments) -> Result<(), String> {
    let mut options = export::Options::default();
    if let Some(value) = arguments.value("--seed")? {
        options.seed = value;
    }
    if let Some(value) = arguments.value("--mutated")? {
        options.mutated = value;
    }
    let [directory] = arguments.rest.as_slice() else {
        return Err("export needs exactly one directory".to_owned());
    };
    let added = export::export(&PathBuf::from(directory), &options)?;
    println!(
        "seed={} mutated={} added={added}",
        options.seed, options.mutated
    );
    Ok(())
}

fn main() -> ExitCode {
    let mut rest: Vec<String> = std::env::args().skip(1).collect();
    if rest.is_empty() {
        eprintln!("usage: fuzz-run list | run | replay | export (see the source header)");
        return ExitCode::from(2);
    }
    let command = rest.remove(0);
    let arguments = Arguments { rest };
    let outcome = match command.as_str() {
        "list" => {
            for target in TARGETS {
                println!("{}", target.name);
            }
            Ok(true)
        }
        "run" => run(arguments),
        "replay" => replay(&arguments.rest),
        "export" => export_command(arguments).map(|()| true),
        other => Err(format!("unknown command {other}")),
    };
    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => {
            eprintln!("fuzz-run: {message}");
            ExitCode::from(2)
        }
    }
}
