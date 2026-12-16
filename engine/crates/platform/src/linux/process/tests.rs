// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

#![cfg(test)]

use std::{
    cell::Cell,
    env,
    fs::DirBuilder,
    io::{BufRead, BufReader, PipeReader, PipeWriter, Read},
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::fs::DirBuilderExt},
    path::PathBuf,
    process::{self, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

use impluvium_testkit::process as fixture;
use rustix::process::{getpgid, getsid};

use super::*;
use crate::run_guard::RunGuard;

type TestResult = Result<(), Box<dyn std::error::Error>>;

thread_local! {
    static PID_REUSE: Cell<Option<(Pid, Pid)>> = const { Cell::new(None) };
}

pub(super) fn resolve_pid(pid: Pid) -> Pid {
    match PID_REUSE.get() {
        Some((old, replacement)) if pid == old => replacement,
        _ => pid,
    }
}

fn isolated(test: &str, run: fn(&str) -> TestResult) -> TestResult {
    let name = format!("linux::process::tests::{test}");
    match fixture::role().as_deref().and_then(std::ffi::OsStr::to_str) {
        None => {
            let mut command = fixture::reexec(&name, "owner")?;
            if test == "inherited_sigchld_ignore" {
                // SAFETY: The hook calls only async-signal-safe sigaction and
                // sets the child disposition before exec.
                unsafe {
                    command.pre_exec(|| set_signal_action(libc::SIGCHLD, libc::SIG_IGN));
                }
            }
            // Capture the nested libtest output so Cargo's outer test-count
            // audit sees only one suite. Leave diagnostic stderr visible.
            let output = command.stderr(Stdio::inherit()).output()?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "isolated test failed: {test}\n{stdout}",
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
                    eprintln!("process fixture timed out");
                    process::exit(124);
                }
            });
            let result = run(&name);
            drop(done);
            watchdog.join().expect("watchdog thread");
            result
        }
        Some(role) => Ok(fixture::run(&name, role)?),
    }
}

struct Gate {
    messages: BufReader<PipeReader>,
    release: PipeWriter,
}

impl Gate {
    fn command(test: &str, role: &str) -> io::Result<(Command, Self)> {
        let (input, release) = io::pipe()?;
        let (messages, output) = io::pipe()?;
        let mut command = fixture::reexec(test, role)?;
        command
            .stdin(Stdio::from(input))
            .stdout(Stdio::from(output));
        Ok((
            command,
            Self {
                messages: BufReader::new(messages),
                release,
            },
        ))
    }

    fn ready(&mut self) -> io::Result<Pid> {
        let mut line = String::new();
        while self.messages.read_line(&mut line)? != 0 {
            if let Some(pid) = line
                .trim()
                .strip_prefix(fixture::READY_PREFIX)
                .and_then(parse_pid)
            {
                return Ok(pid);
            }
            line.clear();
        }
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "fixture exited before readiness",
        ))
    }
}

fn assert_kind<T>(result: Result<T, Error>, expected: ErrorKind) {
    assert_eq!(result.err().map(|error| error.kind()), Some(expected));
}

fn assert_exit(owner: &mut WaitOwner, pid: Pid, cause: ExitCause) -> TestResult {
    assert_eq!(owner.next_exit()?, Some(ChildExit { pid, cause }));
    Ok(())
}

fn assert_drained(owner: &mut WaitOwner) -> TestResult {
    assert_eq!(owner.next_exit()?, None);
    assert_eq!(owner.next_exit()?, None);
    Ok(())
}

fn adopted_leaf(test: &str, role: &str) -> TestResult {
    let (command, mut gate) = Gate::command(test, role)?;
    let mut owner = WaitOwner::spawn(command)?;
    let main = owner.main_process().expect("main pidfd").stamp.pid;
    let leaf = gate.ready()?;
    let first = owner.next_exit()?.expect("first exit");
    let second = owner.next_exit()?.expect("second exit");
    assert_ne!(first.pid, second.pid);
    for event in [first, second] {
        assert_ne!(event.pid, leaf);
        let expected = if event.pid == main {
            fixture::CHILD_EXIT
        } else {
            fixture::BRANCH_EXIT
        };
        assert_eq!(event.cause, ExitCause::Code(expected));
    }
    assert!(first.pid == main || second.pid == main);
    assert_eq!(proc_stat(leaf)?.parent, Some(getpid()));
    if role == "daemon" {
        let branch = if first.pid == main {
            second.pid
        } else {
            first.pid
        };
        assert_eq!(getsid(Some(leaf))?, branch);
    }
    owner.observe_descendants()?;
    let bound_leaf = owner.descendant(leaf).expect("adopted leaf pidfd").clone();
    assert!(bound_leaf.is_live()?);
    drop(gate.release);
    assert_exit(&mut owner, leaf, ExitCause::Code(fixture::LEAF_EXIT))?;
    assert_drained(&mut owner)?;
    assert_eq!(
        owner.descendant(leaf).expect("retained leaf").stamp,
        bound_leaf.stamp
    );
    assert!(!bound_leaf.is_live()?);
    Ok(())
}

#[test]
fn double_fork() -> TestResult {
    isolated("double_fork", |test| adopted_leaf(test, "double-fork"))
}

#[test]
fn daemon() -> TestResult {
    isolated("daemon", |test| adopted_leaf(test, "daemon"))
}

fn running_session(test: &str) -> Result<(WaitOwner, Gate, Pid, Pid), Box<dyn std::error::Error>> {
    let (command, mut gate) = Gate::command(test, "setsid")?;
    let mut owner = WaitOwner::spawn(command)?;
    let main = owner.main_process().expect("main pidfd").stamp.pid;
    let leaf = gate.ready()?;
    assert_exit(&mut owner, main, ExitCause::Code(fixture::CHILD_EXIT))?;
    let session = proc_stat(leaf)?.parent.expect("session leader");
    assert_eq!(getsid(Some(leaf))?, session);
    assert_eq!(getpgid(Some(leaf))?, session);
    assert_eq!(proc_stat(session)?.parent, Some(getpid()));
    owner.observe_descendants()?;
    assert!(owner.descendant(session).is_some());
    assert!(owner.descendant(leaf).is_some());
    Ok((owner, gate, session, leaf))
}

#[test]
fn setsid() -> TestResult {
    isolated("setsid", |test| {
        let (mut owner, gate, session, leaf) = running_session(test)?;
        drop(gate.release);
        let mut exits = [
            owner.next_exit()?.expect("exit"),
            owner.next_exit()?.expect("exit"),
        ];
        exits.sort_by_key(|event| event.pid.as_raw_pid());
        let mut expected = [
            ChildExit {
                pid: session,
                cause: ExitCause::Code(fixture::BRANCH_EXIT),
            },
            ChildExit {
                pid: leaf,
                cause: ExitCause::Code(fixture::LEAF_EXIT),
            },
        ];
        expected.sort_by_key(|event| event.pid.as_raw_pid());
        assert_eq!(exits, expected);
        assert_drained(&mut owner)
    })
}

fn sigchld_disposition() -> io::Result<libc::sighandler_t> {
    // SAFETY: A zeroed sigaction has valid integer fields and an empty mask.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: A null input queries the disposition and action is writable.
    let status = unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut action) };
    if status == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(action.sa_sigaction)
}

#[test]
fn inherited_sigchld_ignore() -> TestResult {
    isolated("inherited_sigchld_ignore", |test| {
        assert_eq!(sigchld_disposition()?, libc::SIG_IGN);
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        assert_eq!(sigchld_disposition()?, libc::SIG_DFL);
        let pid = gate.ready()?;
        assert_eq!(owner.main_process().expect("main pidfd").stamp.pid, pid);
        assert_eq!(getpgid(Some(pid))?, pid);
        drop(gate.release);
        assert_exit(&mut owner, pid, ExitCause::Code(fixture::CHILD_EXIT))?;
        assert_drained(&mut owner)
    })
}

extern "C" fn interrupt_wait(_: libc::c_int) {}

fn unblock_wait_interrupt() -> io::Result<()> {
    let mut mask = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigemptyset initializes the writable mask before either
    // subsequent call uses it. No previous mask is requested.
    let status = unsafe {
        if libc::sigemptyset(mask.as_mut_ptr()) == -1
            || libc::sigaddset(mask.as_mut_ptr(), libc::SIGUSR1) == -1
        {
            return Err(io::Error::last_os_error());
        }
        libc::pthread_sigmask(libc::SIG_UNBLOCK, mask.as_ptr(), std::ptr::null_mut())
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status));
    }
    Ok(())
}

#[test]
fn interrupted_wait() -> TestResult {
    isolated("interrupted_wait", |test| {
        set_signal_action(
            libc::SIGUSR1,
            interrupt_wait as *const () as libc::sighandler_t,
        )?;
        unblock_wait_interrupt()?;
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        let pid = gate.ready()?;
        // SAFETY: pthread_self returns the live calling thread's identifier.
        let waiter = unsafe { libc::pthread_self() };
        let (start, started) = mpsc::sync_channel(0);
        let (interrupted, retry) = mpsc::channel();
        let release = gate.release;
        let sender = thread::spawn(move || {
            started.recv().expect("wait starts");
            let mut observed = false;
            // Repeat until the owner observes EINTR. Delivery immediately
            // before entry into wait can otherwise miss the syscall.
            for _ in 0..500 {
                // SAFETY: The owner thread remains alive until this thread joins.
                let status = unsafe { libc::pthread_kill(waiter, libc::SIGUSR1) };
                assert_eq!(status, 0);
                match retry.recv_timeout(Duration::from_millis(10)) {
                    Ok(()) => {
                        observed = true;
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(release);
            observed
        });
        let mut start = Some(start);
        let mut interrupted = Some(interrupted);
        let result = owner.next_exit_with(|| {
            if let Some(start) = start.take() {
                start.send(()).expect("sender ready");
            }
            let result = wait(WaitOptions::empty());
            if matches!(result, Err(Errno::INTR))
                && let Some(interrupted) = interrupted.take()
            {
                interrupted.send(()).expect("sender active");
            }
            result
        });
        drop(interrupted);
        assert!(
            sender.join().expect("signal sender"),
            "wait was never interrupted"
        );
        assert_eq!(
            result?,
            Some(ChildExit {
                pid,
                cause: ExitCause::Code(fixture::CHILD_EXIT),
            })
        );
        assert_drained(&mut owner)
    })
}

#[test]
fn trace_stop() -> TestResult {
    isolated("trace_stop", |test| {
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        let pid = gate.ready()?;
        let null = std::ptr::null_mut::<libc::c_void>();
        // SAFETY: PTRACE_ATTACH uses no memory arguments. The tracee is
        // the live gated child, and this thread owns the wait loop.
        let attached = unsafe { libc::ptrace(libc::PTRACE_ATTACH, pid.as_raw_pid(), null, null) };
        if attached == -1 {
            let error = io::Error::last_os_error();
            drop(gate.release);
            let _ = owner.next_exit();
            return Err(format!("PTRACE_ATTACH failed: {error}").into());
        }
        let mut release = Some(gate.release);
        let exit = owner.next_exit_with(|| {
            let result = wait(WaitOptions::empty());
            if let Ok(Some((stopped_pid, status))) = result
                && status.stopped()
            {
                assert_eq!(stopped_pid, pid);
                assert!(release.take().is_some(), "duplicate trace stop");
            }
            result
        })?;
        assert!(release.is_none(), "trace stop was not observed");
        assert_eq!(
            exit,
            Some(ChildExit {
                pid,
                cause: ExitCause::Code(fixture::CHILD_EXIT),
            })
        );
        assert_drained(&mut owner)
    })
}

#[test]
fn failed_spawn() -> TestResult {
    isolated("failed_spawn", |test| {
        let directory = TestDirectory::new()?;
        assert_kind(
            WaitOwner::spawn(Command::new(directory.0.join("missing-program"))),
            ErrorKind::NotFound,
        );
        assert!(matches!(wait(WaitOptions::NOHANG), Err(Errno::CHILD)));
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        let pid = gate.ready()?;
        // A second claim must fail before spawning or enabling another wait path.
        assert_kind(
            WaitOwner::spawn(fixture::reexec(test, "child")?),
            ErrorKind::Busy,
        );
        drop(gate.release);
        assert_exit(&mut owner, pid, ExitCause::Code(fixture::CHILD_EXIT))?;
        assert_drained(&mut owner)
    })
}

#[test]
fn reused_pid_cannot_signal_replacement() -> TestResult {
    isolated("reused_pid_cannot_signal_replacement", |test| {
        let (mut owner, gate, session, leaf) = running_session(test)?;
        let dir = TestDirectory::new()?;
        let mut guard = RunGuard::acquire(&dir.0)?;
        let original = owner.descendant(session).expect("session pidfd").clone();
        guard.write_record(&original)?;
        let record = guard.read_record()?;
        guard.signal(Signal::KILL)?;
        assert_exit(&mut owner, session, ExitCause::Signal(libc::SIGKILL))?;

        // Make fresh numeric lookups resolve to the live replacement while
        // the run guard retains the original, exited process's pidfd.
        let recorded_pid = original.stamp.pid;
        PID_REUSE.set(Some((recorded_pid, leaf)));
        assert_eq!(resolve_pid(recorded_pid), leaf);
        assert!(pidfd_is_live(&open_pidfd(recorded_pid)?)?);
        assert!(!original.is_live()?);
        assert_kind(guard.signal(Signal::KILL), ErrorKind::IdentityChanged);

        // A live handle with the same recorded stamp cannot replace the binding.
        let mut replacement = owner.descendant(leaf).expect("leaf pidfd").clone();
        replacement.stamp = original.stamp;
        assert_kind(guard.write_record(&replacement), ErrorKind::AlreadyExists);
        drop(guard);
        let mut recovered = RunGuard::acquire(&dir.0)?;
        assert_eq!(recovered.read_record()?, record);
        assert_kind(
            recovered.write_record(&replacement),
            ErrorKind::AlreadyExists,
        );
        assert_kind(recovered.signal(Signal::KILL), ErrorKind::IdentityChanged);
        PID_REUSE.set(None);
        drop(gate.release);
        assert_exit(&mut owner, leaf, ExitCause::Code(fixture::LEAF_EXIT))?;
        assert_drained(&mut owner)
    })
}

#[test]
fn replaced_lock_cannot_signal() -> TestResult {
    isolated("replaced_lock_cannot_signal", |test| {
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        let pid = gate.ready()?;
        let dir = TestDirectory::new()?;
        let mut guard = RunGuard::acquire(&dir.0)?;
        let child = owner.main_process().expect("main pidfd");
        guard.write_record(child)?;
        assert_kind(RunGuard::acquire(&dir.0), ErrorKind::Busy);
        let lock = dir.0.join("run.lock");
        fs::rename(&lock, dir.0.join("old.lock"))?;
        assert_kind(guard.signal(Signal::KILL), ErrorKind::IdentityChanged);
        fs::create_dir(&lock)?;
        assert_kind(RunGuard::acquire(&dir.0), ErrorKind::IdentityChanged);
        fs::remove_dir(&lock)?;
        drop(fs::File::create_new(lock)?);
        assert_kind(guard.read_record(), ErrorKind::IdentityChanged);
        assert_kind(guard.signal(Signal::KILL), ErrorKind::IdentityChanged);
        let mut recovered = RunGuard::acquire(&dir.0)?;
        assert_kind(recovered.read_record(), ErrorKind::IdentityChanged);
        assert_kind(recovered.signal(Signal::KILL), ErrorKind::IdentityChanged);
        assert_kind(recovered.write_record(child), ErrorKind::IdentityChanged);
        drop(gate.release);
        assert_exit(&mut owner, pid, ExitCause::Code(fixture::CHILD_EXIT))?;
        assert_drained(&mut owner)
    })
}

#[test]
fn stale_boot_id_cannot_signal() -> TestResult {
    isolated("stale_boot_id_cannot_signal", |test| {
        let (command, mut gate) = Gate::command(test, "child")?;
        let mut owner = WaitOwner::spawn(command)?;
        let pid = gate.ready()?;
        let dir = TestDirectory::new()?;
        let mut guard = RunGuard::acquire(&dir.0)?;
        let child = owner.main_process().expect("main pidfd");
        guard.write_record(child)?;
        let path = dir.0.join("run.record");
        let original = fs::read_to_string(&path)?;
        let boot = child.stamp.boot.as_str();
        let other_boot = if boot.starts_with('0') { "1" } else { "0" };
        let other_boot = format!("{other_boot}{}", &boot[1..]);
        fs::write(&path, original.replacen(boot, &other_boot, 1))?;
        assert_kind(guard.signal(Signal::KILL), ErrorKind::IdentityChanged);
        fs::write(&path, original.replacen(boot, "malformed-boot-id", 1))?;
        assert_kind(guard.read_record(), ErrorKind::IdentityChanged);
        assert_kind(guard.signal(Signal::KILL), ErrorKind::IdentityChanged);
        drop(gate.release);
        assert_exit(&mut owner, pid, ExitCause::Code(fixture::CHILD_EXIT))?;
        assert_drained(&mut owner)
    })
}

#[test]
fn launch_is_unavailable() -> TestResult {
    let (mut read, write) = io::pipe()?;
    let mut command = fixture::reexec("unused process fixture", "child")?;
    // SAFETY: The hook calls async-signal-safe write on an inherited pipe.
    // Even a child that fails to exec would leave a byte behind.
    unsafe {
        command.pre_exec(move || {
            let mark = 1u8;
            if libc::write(write.as_raw_fd(), (&raw const mark).cast(), 1) == 1 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    assert_kind(launch(command), ErrorKind::NotAvailable);
    let mut marks = Vec::new();
    read.read_to_end(&mut marks)?;
    assert!(marks.is_empty());
    Ok(())
}

pub(crate) struct TestDirectory(pub(crate) PathBuf);

impl TestDirectory {
    pub(crate) fn new() -> io::Result<Self> {
        for attempt in 0..100 {
            let dir = env::temp_dir().join(format!(
                "impluvium-process-test-{}-{attempt}",
                process::id()
            ));
            match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self(dir)),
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
