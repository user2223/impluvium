// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(test)]
#![allow(
    clippy::disallowed_macros,
    reason = "test fixtures report to the test harness"
)]

use std::{
    env,
    ffi::OsStr,
    fs::{self, DirBuilder},
    io::{self, BufRead, BufReader},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{self, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

use impluvium_platform::{
    error::ErrorKind,
    linux::process::{ExitCause, RunStartState},
};
use impluvium_testkit::process as fixture;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const ABORT_ASSERTION: &str = "stub received go after the abort signal";

fn isolated(test: &str, run: impl FnOnce(&str) -> TestResult) -> TestResult {
    let name = format!("start_gate::tests::{test}");
    match fixture::role().as_deref().and_then(OsStr::to_str) {
        None => {
            // Keep nested libtest output out of the outer test-count audit.
            let output = fixture::reexec(&name, "owner")?.output()?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "isolated test failed: {test}\n{stdout}\n{stderr}"
            );
            Ok(())
        }
        Some("owner") => {
            let (done, deadline) = mpsc::channel::<()>();
            let watchdog = thread::spawn(move || {
                if matches!(
                    deadline.recv_timeout(Duration::from_secs(30)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    eprintln!("start gate fixture timed out");
                    process::exit(124);
                }
            });
            let result = run(&name);
            drop(done);
            assert!(watchdog.join().is_ok());
            result
        }
        Some(role) => Ok(fixture::run(&name, role)?),
    }
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        for attempt in 0..100 {
            let path =
                env::temp_dir().join(format!("impluvium-start-test-{}-{attempt}", process::id()));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn expect_abort(stub: &mut PreparedStub<'_>, guard: &RunGuard) -> TestResult {
    assert_eq!(
        stub.next_exit(guard)?.map(|event| event.cause),
        Some(ExitCause::Code(fixture::START_ABORTED_EXIT)),
        "{ABORT_ASSERTION}"
    );
    assert!(stub.next_exit(guard)?.is_none());
    Ok(())
}

fn signal_wins(test: &str, signal: StartSignal) -> TestResult {
    let directory = TestDirectory::new()?;
    let gate = StartGate::arm()?;
    let mut guard = RunGuard::acquire(&directory.0)?;
    let mut stub = gate.spawn_stub(fixture::reexec(test, "start-stub")?)?;

    signal.raise()?;
    assert_eq!(gate.state(), GateState::Aborted(signal));
    let outcome = gate.release(&mut guard, &mut stub)?;

    expect_abort(&mut stub, &guard)?;
    assert_eq!(outcome, StartOutcome::Aborted(signal));
    assert_eq!(gate.state(), GateState::Aborted(signal));
    assert_eq!(guard.start_state()?, RunStartState::MayHaveStarted);
    assert_eq!(gate.forward_pending(&guard)?, None);
    assert_eq!(
        gate.release(&mut guard, &mut stub)
            .err()
            .map(|error| error.kind()),
        Some(ErrorKind::InvalidInput)
    );
    Ok(())
}

fn release_wins(test: &str, signal: StartSignal) -> TestResult {
    let directory = TestDirectory::new()?;
    let gate = StartGate::arm()?;
    let mut guard = RunGuard::acquire(&directory.0)?;
    let (reader, writer) = io::pipe()?;
    let mut command = fixture::reexec(test, "start-stub-wait")?;
    command.stdout(Stdio::from(writer));
    let mut stub = gate.spawn_stub(command)?;

    let outcome = gate.release(&mut guard, &mut stub)?;
    assert_eq!(outcome, StartOutcome::Released);
    signal.raise()?;
    assert_eq!(guard.start_state()?, RunStartState::MayHaveStarted);
    assert_eq!(
        gate.release(&mut guard, &mut stub)
            .err()
            .map(|error| error.kind()),
        Some(ErrorKind::InvalidInput)
    );

    let ready_pid = ready_stub(reader)?;
    assert_eq!(gate.forward_pending(&guard)?, Some(signal));
    assert_eq!(gate.forward_pending(&guard)?, None);
    assert_eq!(
        stub.next_exit(&guard)?
            .map(|event| (event.pid(), event.cause)),
        Some((ready_pid, ExitCause::Signal(signal.number())))
    );
    assert!(stub.next_exit(&guard)?.is_none());
    Ok(())
}

fn ready_stub(reader: io::PipeReader) -> Result<i32, Box<dyn std::error::Error>> {
    // The stub announces only after it reads exactly `go` and then EOF.
    for line in BufReader::new(reader).lines() {
        if let Some(pid) = line?.strip_prefix(fixture::READY_PREFIX) {
            return Ok(pid.parse()?);
        }
    }
    Err(io::Error::other("stub exited before receiving go").into())
}

#[test]
fn release_after_abort_never_sends_go() -> TestResult {
    isolated("release_after_abort_never_sends_go", |test| {
        signal_wins(test, StartSignal::Term)
    })
}

#[test]
fn int_before_release() -> TestResult {
    isolated("int_before_release", |test| {
        signal_wins(test, StartSignal::Int)
    })
}

#[test]
fn hup_before_release() -> TestResult {
    isolated("hup_before_release", |test| {
        signal_wins(test, StartSignal::Hup)
    })
}

#[test]
fn term_after_release() -> TestResult {
    isolated("term_after_release", |test| {
        release_wins(test, StartSignal::Term)
    })
}

#[test]
fn int_after_release() -> TestResult {
    isolated("int_after_release", |test| {
        release_wins(test, StartSignal::Int)
    })
}

#[test]
fn hup_after_release() -> TestResult {
    isolated("hup_after_release", |test| {
        release_wins(test, StartSignal::Hup)
    })
}

#[test]
fn delayed_signal_consumption() -> TestResult {
    isolated("delayed_signal_consumption", |test| {
        let directory = TestDirectory::new()?;
        let gate = StartGate::arm()?;
        let mut guard = RunGuard::acquire(&directory.0)?;
        let mut stub = gate.spawn_stub(fixture::reexec(test, "start-stub")?)?;

        StartSignal::Int.raise()?;
        StartSignal::Term.raise()?;
        // Defer all consumer work until after the release attempt. The first
        // handler delivery alone must prevent the stub from receiving go.
        assert_eq!(
            gate.release(&mut guard, &mut stub)?,
            StartOutcome::Aborted(StartSignal::Int)
        );
        expect_abort(&mut stub, &guard)?;
        assert_eq!(gate.forward_pending(&guard)?, None);
        Ok(())
    })
}

#[test]
fn record_failure_keeps_stub_closed() -> TestResult {
    isolated("record_failure_keeps_stub_closed", |test| {
        let directory = TestDirectory::new()?;
        let gate = StartGate::arm()?;
        let mut guard = RunGuard::acquire(&directory.0)?;
        let mut stub = gate.spawn_stub(fixture::reexec(test, "start-stub")?)?;
        fs::write(directory.0.join("run.record"), b"invalid record")?;

        assert_eq!(
            gate.release(&mut guard, &mut stub)
                .err()
                .map(|error| error.kind()),
            Some(ErrorKind::IdentityChanged)
        );
        assert_eq!(gate.state(), GateState::Armed);
        expect_abort(&mut stub, &guard)
    })
}

#[test]
fn failed_go_write_keeps_release_terminal() -> TestResult {
    const TEST: &str = "failed_go_write_keeps_release_terminal";
    isolated(TEST, |test| {
        let directory = TestDirectory::new()?;
        let gate = StartGate::arm()?;
        let mut guard = RunGuard::acquire(&directory.0)?;
        let mut stub = gate.spawn_stub(fixture::reexec(test, "start-stub-exits")?)?;
        expect_abort(&mut stub, &guard)?;

        assert_eq!(
            gate.release(&mut guard, &mut stub)
                .err()
                .map(|error| error.kind()),
            Some(ErrorKind::Io)
        );
        assert_eq!(gate.state(), GateState::Released);
        assert_eq!(guard.start_state()?, RunStartState::MayHaveStarted);
        assert_eq!(
            gate.release(&mut guard, &mut stub)
                .err()
                .map(|error| error.kind()),
            Some(ErrorKind::InvalidInput)
        );
        Ok(())
    })
}

#[test]
fn forwarding_retains_signal_after_record_open_failure() -> TestResult {
    const TEST: &str = "forwarding_retains_signal_after_record_open_failure";
    isolated(TEST, |test| {
        let directory = TestDirectory::new()?;
        let gate = StartGate::arm()?;
        let mut guard = RunGuard::acquire(&directory.0)?;
        let (reader, writer) = io::pipe()?;
        let mut command = fixture::reexec(test, "start-stub-wait")?;
        command.stdout(Stdio::from(writer));
        let mut stub = gate.spawn_stub(command)?;
        assert_eq!(gate.release(&mut guard, &mut stub)?, StartOutcome::Released);
        let pid = ready_stub(reader)?;

        let record = directory.0.join("run.record");
        let held = directory.0.join("held.record");
        fs::rename(&record, &held)?;
        StartSignal::Term.raise()?;
        assert_eq!(
            gate.forward_pending(&guard).err().map(|error| error.kind()),
            Some(ErrorKind::IdentityChanged)
        );
        fs::rename(&held, &record)?;
        assert_eq!(gate.forward_pending(&guard)?, Some(StartSignal::Term));
        assert_eq!(gate.forward_pending(&guard)?, None);
        assert_eq!(
            stub.next_exit(&guard)?
                .map(|event| (event.pid(), event.cause)),
            Some((pid, ExitCause::Signal(StartSignal::Term.number())))
        );
        assert!(stub.next_exit(&guard)?.is_none());
        Ok(())
    })
}
