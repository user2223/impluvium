// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Termination notification and stdout readiness for a command-line process.

use std::{
    io::{self, Stdout},
    sync::atomic::{AtomicI32, AtomicU64, Ordering},
    time::Duration,
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::process::set_signal_action;

static SIGNAL: AtomicI32 = AtomicI32::new(0);
static DEADLINE_MILLIS: AtomicU64 = AtomicU64::new(0);

extern "C" fn request_stop(signal: libc::c_int) {
    // SAFETY: Linux exposes this thread's errno through a non-null pointer.
    // Restore it after the async-signal-safe clock read.
    let deadline = unsafe {
        let errno = libc::__errno_location();
        let saved = *errno;
        let deadline = monotonic_millis().map_or(1, |now| now.saturating_add(5_000));
        *errno = saved;
        deadline
    };
    if DEADLINE_MILLIS
        .compare_exchange(0, deadline, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        SIGNAL.store(signal, Ordering::Release);
    }
}

fn monotonic_millis() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: The pointer refers to a writable timespec for the duration of the call.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 {
        return None;
    }
    let seconds = u64::try_from(time.tv_sec).ok()?;
    let nanos = u64::try_from(time.tv_nsec).ok()?;
    Some(
        seconds
            .saturating_mul(1_000)
            .saturating_add(nanos / 1_000_000),
    )
}

/// Install process-wide SIGINT and SIGTERM handlers before starting job threads.
pub fn install() -> io::Result<()> {
    let handler = request_stop as *const () as libc::sighandler_t;
    set_signal_action(libc::SIGPIPE, libc::SIG_IGN)?;
    set_signal_action(libc::SIGINT, handler)?;
    set_signal_action(libc::SIGTERM, handler)?;
    // SAFETY: The signal-set calls initialize a local set and add two valid
    // signal constants. pthread_sigmask reads the set and takes no output pointer.
    let result = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut())
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result))
    }
}

/// The shell exit code for the first requested termination, if any.
pub fn exit_code() -> Option<u8> {
    match SIGNAL.load(Ordering::Acquire) {
        libc::SIGINT => Some(130),
        libc::SIGTERM => Some(143),
        _ => None,
    }
}

/// Time left to report cancellation, measured from the first request.
pub fn remaining() -> Duration {
    let deadline = DEADLINE_MILLIS.load(Ordering::Acquire);
    monotonic_millis().map_or(Duration::ZERO, |now| {
        Duration::from_millis(deadline.saturating_sub(now))
    })
}

/// Raw stdout writes without changing the inherited descriptor status flags.
pub struct PollingStdout(Stdout);

impl PollingStdout {
    pub fn open() -> Self {
        Self(io::stdout())
    }

    pub fn wait_writable(&self, timeout: Duration) -> io::Result<bool> {
        let timeout = Timespec {
            tv_sec: i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(timeout.subsec_nanos()),
        };
        let mut fds = [PollFd::new(&self.0, PollFlags::OUT)];
        // A hangup or poll error event also warrants a write so callers see
        // the actual descriptor error, including EPIPE.
        Ok(poll(&mut fds, Some(&timeout))? != 0)
    }

    /// Readiness is advisory when another writer races for space. The caller
    /// must keep this potentially blocking operation off its cancellation path.
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        Ok(rustix::io::write(&self.0, bytes)?)
    }
}
