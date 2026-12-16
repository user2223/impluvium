// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Linux process fixtures that re-execute the calling test binary.

use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    process::{self, Command},
    sync::mpsc,
    time::Duration,
};

/// Select one test in a fresh test process and give it a fixture role.
pub fn reexec(test: &str, role: &str) -> io::Result<Command> {
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env("IMPLUVIUM_PROCESS_TEST_ROLE", role);
    Ok(command)
}

pub fn role() -> Option<OsString> {
    env::var_os("IMPLUVIUM_PROCESS_TEST_ROLE")
}

pub const CHILD_EXIT: i32 = 7;
pub const BRANCH_EXIT: i32 = 8;
pub const LEAF_EXIT: i32 = 9;
pub const START_ABORTED_EXIT: i32 = 10;
pub const START_RELEASED_EXIT: i32 = 11;
pub const READY_PREFIX: &str = "fixture-ready ";

/// Run a fixture role. Branches pass their standard streams to their
/// descendants. Leaves report readiness and then wait for EOF on stdin.
#[allow(
    clippy::zombie_processes,
    reason = "The test subreaper adopts the leaf"
)]
pub fn run(test: &str, role: &str) -> io::Result<()> {
    match role {
        "child" => gated_exit(CHILD_EXIT),
        "leaf" => gated_exit(LEAF_EXIT),
        "start-stub" => start_stub(false),
        "start-stub-wait" => start_stub(true),
        "start-stub-exits" => process::exit(START_ABORTED_EXIT),
        "double-fork" => spawn_then_exit(test, "branch", CHILD_EXIT),
        "branch" => spawn_then_exit(test, "leaf", BRANCH_EXIT),
        "daemon" => spawn_then_exit(test, "daemon-branch", CHILD_EXIT),
        "daemon-branch" => {
            rustix::process::setsid()?;
            spawn_then_exit(test, "leaf", BRANCH_EXIT)
        }
        "setsid" => spawn_then_exit(test, "session", CHILD_EXIT),
        "session" => {
            rustix::process::setsid()?;
            drop(reexec(test, "leaf")?.spawn()?);
            wait_for_release()?;
            process::exit(BRANCH_EXIT)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown fixture role",
        )),
    }
}

#[allow(
    clippy::zombie_processes,
    reason = "The test subreaper adopts the next stage"
)]
fn spawn_then_exit(test: &str, role: &str, code: i32) -> io::Result<()> {
    drop(reexec(test, role)?.spawn()?);
    process::exit(code)
}

fn gated_exit(code: i32) -> io::Result<()> {
    announce()?;
    wait_for_release()?;
    process::exit(code)
}

fn start_stub(wait_for_signal: bool) -> io::Result<()> {
    let mut message = Vec::new();
    io::stdin().lock().read_to_end(&mut message)?;
    match message.as_slice() {
        b"" => process::exit(START_ABORTED_EXIT),
        b"go" if !wait_for_signal => process::exit(START_RELEASED_EXIT),
        b"go" => {
            announce()?;
            let (_keep_open, wait) = mpsc::channel::<()>();
            let _ = wait.recv_timeout(Duration::from_secs(30));
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "released stub did not receive a signal",
            ))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected start pipe message",
        )),
    }
}

fn announce() -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "\n{READY_PREFIX}{}", process::id())?;
    output.flush()
}

fn wait_for_release() -> io::Result<()> {
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    Ok(())
}
