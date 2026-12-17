// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![forbid(unsafe_code)]

use std::{env, io, io::Write, process::ExitCode};

#[cfg(target_os = "linux")]
mod build;
#[cfg(target_os = "linux")]
mod options;
#[cfg(target_os = "linux")]
mod publication;
#[cfg(target_os = "linux")]
mod report;

const FORMAT: &str = "v3";

fn version_line() -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!("impluvium-manifest {version} (formats: {FORMAT})")
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(target_os = "linux")]
    {
        linux_main(&args)
    }
    #[cfg(not(target_os = "linux"))]
    {
        if matches!(args.as_slice(), [flag] if flag == "--version") {
            return match writeln!(io::stdout().lock(), "{}", version_line()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::from(4),
                Err(_) => ExitCode::FAILURE,
            };
        }
        let _ = writeln!(io::stderr().lock(), "manifest construction requires Linux");
        ExitCode::FAILURE
    }
}

#[cfg(target_os = "linux")]
fn linux_main(args: &[std::ffi::OsString]) -> ExitCode {
    use impluvium_platform::linux::termination;

    if let Err(error) = termination::install() {
        let _ = writeln!(
            io::stderr().lock(),
            "cannot install termination handlers: {error}"
        );
        return ExitCode::FAILURE;
    }
    let reporter = match report::Reporter::open() {
        Ok(reporter) => reporter,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "cannot open stdout: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = if matches!(args, [flag] if flag == "--version") {
        reporter.version(version_line())
    } else {
        options::Options::parse(args).and_then(|options| build::run(options, &reporter))
    };
    ExitCode::from(match result {
        Ok(()) => 0,
        Err(error) => reporter.finish_error(error),
    })
}
