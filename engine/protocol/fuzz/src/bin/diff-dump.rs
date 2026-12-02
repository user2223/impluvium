// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Print the protected Rust input's decision for every saved input below a
//! directory, one JSON line each. The reference reader prints the same lines.

use impluvium_protocol_fuzz::decision;
use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [directory] = args.as_slice() else {
        eprintln!("usage: diff-dump DIRECTORY");
        return ExitCode::from(2);
    };
    match decision::dump(Path::new(directory)) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("diff-dump: {message}");
            ExitCode::from(2)
        }
    }
}
