// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Linux child ownership and process handles.

#![allow(dead_code, reason = "The launch connection is deferred")]

use std::{
    collections::HashMap,
    fs,
    io::{self, PipeWriter, Write},
    marker::PhantomData,
    os::unix::process::CommandExt,
    process::Command,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    task::Poll,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    io::Errno,
    process::{
        Pid, PidfdFlags, Signal, WaitOptions, WaitStatus, getpid, pidfd_open, pidfd_send_signal,
        set_child_subreaper, wait,
    },
};

use crate::error::{Error, ErrorKind};

use super::signals::{GateState, StartSignal, StartSignals};

pub use crate::run_guard::{RunGuard, RunStartState};

/// Return `NotAvailable` before creating a process.
pub fn launch(_command: Command) -> Result<(), Error> {
    Err(Error::new(ErrorKind::NotAvailable))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BootId(String);

impl BootId {
    pub(crate) fn read() -> Result<Self, Error> {
        let id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        Self::parse(id.trim()).ok_or_else(stale)
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let valid = text.len() == 36
            && text.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            });
        valid.then(|| Self(text.to_ascii_lowercase()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProcessStamp {
    pub(crate) boot: BootId,
    pub(crate) pid: Pid,
    pub(crate) start_time: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct ProcessHandle {
    stamp: ProcessStamp,
    fd: Rc<OwnedFd>,
}

impl ProcessHandle {
    fn new(fd: OwnedFd, boot: &BootId, pid: Pid, stat: ProcStat) -> Self {
        Self {
            stamp: ProcessStamp {
                boot: boot.clone(),
                pid,
                start_time: stat.start_time,
            },
            fd: Rc::new(fd),
        }
    }

    pub(crate) fn stamp(&self) -> &ProcessStamp {
        &self.stamp
    }

    pub(crate) fn signal(&self, signal: Signal) -> Result<(), Error> {
        if !self.is_live()? {
            return Err(stale());
        }
        match pidfd_send_signal(&*self.fd, signal) {
            Err(Errno::SRCH) => Err(stale()),
            result => result.map_err(os_error),
        }
    }

    fn is_live(&self) -> Result<bool, Error> {
        pidfd_is_live(&self.fd)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitCause {
    Code(i32),
    Signal(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChildExit {
    pub(crate) pid: Pid,
    pub cause: ExitCause,
}

impl ChildExit {
    pub fn pid(&self) -> i32 {
        self.pid.as_raw_pid()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartOutcome {
    Aborted(StartSignal),
    Released,
}

/// A pipe-gated child under the signal guard and the sole wait owner.
pub struct PreparedStub<'signals> {
    owner: WaitOwner,
    writer: Option<PipeWriter>,
    signals: &'signals StartSignals,
}

impl<'signals> PreparedStub<'signals> {
    pub(super) fn spawn(
        signals: &'signals StartSignals,
        mut command: Command,
    ) -> Result<Self, Error> {
        let (reader, writer) = io::pipe()?;
        command.stdin(reader);
        Ok(Self {
            // The signal guard already installed the SIGCHLD disposition.
            owner: WaitOwner::spawn_with(command, false)?,
            writer: Some(writer),
            signals,
        })
    }

    /// Publish the record under the held lock, then decide the start once.
    /// An abort or publication failure closes the unreleased pipe.
    pub fn release(&mut self, guard: &mut RunGuard) -> Result<StartOutcome, Error> {
        self.release_with(guard, || Ok(()), || Ok(()))
    }

    fn release_with(
        &mut self,
        guard: &mut RunGuard,
        after_record_write: impl FnOnce() -> Result<(), Error>,
        after_transition: impl FnOnce() -> Result<(), Error>,
    ) -> Result<StartOutcome, Error> {
        let mut writer = self
            .writer
            .take()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        let process = self
            .owner
            .main_process()
            .map_err(|error| Error::new(error.kind()))?;
        guard.write_record_with(process, after_record_write)?;
        match self.signals.try_release() {
            Ok(()) => {
                after_transition()?;
                writer.write_all(b"go")?;
                Ok(StartOutcome::Released)
            }
            Err(GateState::Aborted(signal)) => Ok(StartOutcome::Aborted(signal)),
            Err(GateState::Armed | GateState::Released) => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }

    /// Consume one terminal status, servicing forwarded signals and start aborts.
    /// Hold the run guard used for release until the wait owner drains.
    pub fn next_exit(&mut self, guard: &RunGuard) -> Result<Option<ChildExit>, Error> {
        self.next_exit_with(guard, || {})
    }

    fn next_exit_with(
        &mut self,
        guard: &RunGuard,
        mut before_wait: impl FnMut(),
    ) -> Result<Option<ChildExit>, Error> {
        loop {
            // Clear first so any notification after checking for work stays readable.
            self.signals.clear_notification()?;
            let forwarding = match self.signals.state() {
                GateState::Aborted(_) => {
                    drop(self.writer.take());
                    Ok(())
                }
                GateState::Released if !self.owner.main_exited => {
                    self.signals.forward_pending_batch(guard)
                }
                _ => Ok(()),
            };
            // A child can exit during forwarding. Return its status if ready.
            if let Poll::Ready(exit) = self.owner.poll_exit()? {
                return Ok(exit);
            }
            forwarding?;
            before_wait();
            self.signals.wait_for_notification()?;
        }
    }
}

static WAIT_OWNER_CLAIMED: AtomicBool = AtomicBool::new(false);

/// The sole child owner in a dedicated supervisor process.
///
/// The supervisor must arrange that all child creation and tracing belong
/// to this owner. Waits and trace detachment stay on the spawning thread.
pub(crate) struct WaitOwner {
    boot: BootId,
    main_pid: Pid,
    main: Result<ProcessHandle, Error>,
    descendants: HashMap<Pid, Vec<ProcessHandle>>,
    main_exited: bool,
    on_owner_thread: PhantomData<Rc<()>>,
}

impl WaitOwner {
    pub(crate) fn spawn(command: Command) -> Result<Self, Error> {
        Self::spawn_with(command, true)
    }

    fn spawn_with(mut command: Command, reset_disposition: bool) -> Result<Self, Error> {
        WAIT_OWNER_CLAIMED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::new(ErrorKind::Busy))?;
        let result = Self::spawn_claimed(&mut command, reset_disposition);
        if result.is_err() {
            WAIT_OWNER_CLAIMED.store(false, Ordering::Release);
        }
        result
    }

    #[allow(
        clippy::zombie_processes,
        reason = "The raw wait owner reaps the child"
    )]
    fn spawn_claimed(command: &mut Command, reset_disposition: bool) -> Result<Self, Error> {
        let owner = getpid();
        let proc_pid = fs::read_link("/proc/self")?;
        if proc_pid.to_str().and_then(parse_pid) != Some(owner) {
            return Err(Error::new(ErrorKind::NotAvailable));
        }
        let boot = BootId::read()?;
        // Check pidfd support before starting the child.
        drop(open_pidfd(owner).map_err(os_error)?);
        set_child_subreaper(Some(Pid::INIT)).map_err(os_error)?;
        if reset_disposition {
            reset_sigchld()?;
        }

        let child = command.process_group(0).spawn()?;
        let main_pid = Pid::from_child(&child);
        // No wait has happened, so even an already exited child retains its PID.
        let main = open_pidfd(main_pid).map_err(os_error).and_then(|fd| {
            let stat = proc_stat(main_pid)?;
            if stat.parent != Some(owner) {
                return Err(stale());
            }
            Ok(ProcessHandle::new(fd, &boot, main_pid, stat))
        });
        // Dropping std's handle leaves the child for the owner to reap.
        drop(child);
        Ok(Self {
            boot,
            main_pid,
            main,
            descendants: HashMap::new(),
            main_exited: false,
            on_owner_thread: PhantomData,
        })
    }

    /// Binding can fail after spawn. The owner still reaps the child in that case.
    pub(crate) fn main_process(&self) -> Result<&ProcessHandle, &Error> {
        self.main.as_ref()
    }

    /// Capture the visible descendant tree. Keep every accepted pidfd for the
    /// life of the owner, including a previous binding if its PID is reused.
    pub(crate) fn observe_descendants(&mut self) -> Result<(), Error> {
        let mut children = HashMap::<Pid, Vec<Pid>>::new();
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(parse_pid) else {
                continue;
            };
            if let Some(stat) = visible_stat(pid)?
                && let Some(parent) = stat.parent
            {
                children.entry(parent).or_default().push(pid);
            }
        }

        let owner = getpid();
        let mut parents = vec![owner];
        while let Some(parent) = parents.pop() {
            for pid in children.remove(&parent).into_iter().flatten() {
                if self.observe_child(owner, parent, pid)? {
                    parents.push(pid);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn descendant(&self, pid: Pid) -> Option<&ProcessHandle> {
        self.descendants.get(&pid)?.last()
    }

    fn observe_child(&mut self, owner: Pid, parent: Pid, pid: Pid) -> Result<bool, Error> {
        if pid == self.main_pid && !self.main_exited {
            return self.main.as_ref().map_or(Ok(false), ProcessHandle::is_live);
        }
        let fd = match open_pidfd(pid) {
            Ok(fd) => fd,
            Err(Errno::NOENT | Errno::SRCH | Errno::ACCESS | Errno::PERM) => return Ok(false),
            Err(error) => return Err(os_error(error)),
        };
        let Some(stat) = visible_stat(pid)? else {
            return Ok(false);
        };
        if stat.parent != Some(parent) || !pidfd_is_live(&fd)? {
            return Ok(false);
        }
        // Check the held parent's liveness after reading the child's PPID.
        // This rejects links that could have come from a reused parent PID.
        if parent != owner {
            let bound_parent = if parent == self.main_pid && !self.main_exited {
                self.main.as_ref().ok()
            } else {
                self.descendant(parent)
            };
            if !bound_parent.map_or(Ok(false), ProcessHandle::is_live)? {
                return Ok(false);
            }
        }
        let handles = self.descendants.entry(pid).or_default();
        if !handles.last().map_or(Ok(false), ProcessHandle::is_live)? {
            handles.push(ProcessHandle::new(fd, &self.boot, pid, stat));
        }
        Ok(true)
    }

    /// Consume one terminal status. Completion requires the main exit and
    /// ECHILD, which also accounts for descendants adopted by the subreaper.
    pub(crate) fn next_exit(&mut self) -> Result<Option<ChildExit>, Error> {
        self.next_exit_with(|| wait(WaitOptions::empty()))
    }

    fn next_exit_with(
        &mut self,
        mut wait_one: impl FnMut() -> rustix::io::Result<Option<(Pid, WaitStatus)>>,
    ) -> Result<Option<ChildExit>, Error> {
        loop {
            if let Poll::Ready(exit) = self.poll_exit_with(&mut wait_one)? {
                return Ok(exit);
            }
        }
    }

    fn poll_exit(&mut self) -> Result<Poll<Option<ChildExit>>, Error> {
        self.poll_exit_with(|| wait(WaitOptions::NOHANG))
    }

    fn poll_exit_with(
        &mut self,
        mut wait_one: impl FnMut() -> rustix::io::Result<Option<(Pid, WaitStatus)>>,
    ) -> Result<Poll<Option<ChildExit>>, Error> {
        loop {
            let (pid, status) = match wait_one() {
                Ok(Some(event)) => event,
                Ok(None) => return Ok(Poll::Pending),
                Err(Errno::INTR) => continue,
                Err(Errno::CHILD) if self.main_exited => return Ok(Poll::Ready(None)),
                Err(error) => return Err(os_error(error)),
            };
            if status.stopped() {
                detach_tracee(pid)?;
                continue;
            }
            let cause = if let Some(code) = status.exit_status() {
                ExitCause::Code(code)
            } else if let Some(signal) = status.terminating_signal() {
                ExitCause::Signal(signal)
            } else {
                continue;
            };
            self.main_exited |= pid == self.main_pid;
            return Ok(Poll::Ready(Some(ChildExit { pid, cause })));
        }
    }
}

#[derive(Clone, Copy)]
struct ProcStat {
    parent: Option<Pid>,
    start_time: u64,
}

fn open_pidfd(pid: Pid) -> rustix::io::Result<OwnedFd> {
    #[cfg(test)]
    let pid = tests::resolve_pid(pid);
    pidfd_open(pid, PidfdFlags::empty())
}

fn proc_stat(pid: Pid) -> io::Result<ProcStat> {
    #[cfg(test)]
    let pid = tests::resolve_pid(pid);
    let bytes = fs::read(format!("/proc/{pid}/stat"))?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid process stat");
    // comm can contain whitespace, parentheses and bytes outside UTF-8.
    let fields = bytes
        .rsplit(|byte| *byte == b')')
        .next()
        .and_then(|tail| std::str::from_utf8(tail).ok())
        .ok_or_else(invalid)?;
    let mut fields = fields.split_ascii_whitespace();
    let parent = fields
        .nth(1)
        .and_then(|field| field.parse::<i32>().ok())
        .filter(|&value| value >= 0)
        .ok_or_else(invalid)?;
    // Field 22, counted after the consumed state and PPID fields.
    let start_time = fields
        .nth(17)
        .and_then(|field| field.parse().ok())
        .ok_or_else(invalid)?;
    Ok(ProcStat {
        parent: Pid::from_raw(parent),
        start_time,
    })
}

fn visible_stat(pid: Pid) -> Result<Option<ProcStat>, Error> {
    match proc_stat(pid) {
        Ok(stat) => Ok(Some(stat)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn parse_pid(text: &str) -> Option<Pid> {
    text.parse::<i32>()
        .ok()
        .filter(|&pid| pid > 0)
        .and_then(Pid::from_raw)
}

fn pidfd_is_live(fd: &OwnedFd) -> Result<bool, Error> {
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    let timeout = Timespec::default();
    loop {
        match poll(&mut fds, Some(&timeout)) {
            Ok(ready) => return Ok(ready == 0),
            Err(Errno::INTR) => continue,
            Err(error) => return Err(os_error(error)),
        }
    }
}

fn reset_sigchld() -> Result<(), Error> {
    set_signal_action(libc::SIGCHLD, libc::SIG_DFL).map_err(Error::from)
}

pub(super) fn set_signal_action(
    signal: libc::c_int,
    handler: libc::sighandler_t,
) -> io::Result<()> {
    // SAFETY: A zeroed sigaction has valid integer fields and an empty mask.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler;
    // Installing SIG_DFL with zero flags also clears SA_NOCLDWAIT.
    // SAFETY: The input action is initialized and the output pointer is optional.
    let result = unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn detach_tracee(pid: Pid) -> Result<(), Error> {
    let null = std::ptr::null_mut::<libc::c_void>();
    // SAFETY: This request uses no memory pointers. The owner obtained the
    // trace-stop from wait on this thread. A null data argument sends no signal.
    let result = unsafe { libc::ptrace(libc::PTRACE_DETACH, pid.as_raw_pid(), null, null) };
    if result == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error.into());
        }
    }
    Ok(())
}

pub(crate) fn os_error(error: Errno) -> Error {
    if error == Errno::NOSYS {
        return Error::from_io(ErrorKind::NotAvailable, error.into());
    }
    io::Error::from(error).into()
}

pub(crate) fn stale() -> Error {
    Error::new(ErrorKind::IdentityChanged)
}

mod tests;

#[cfg(test)]
pub(crate) use tests::TestDirectory;
