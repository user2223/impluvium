// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Signal capture for one start in a dedicated Linux supervisor process.

use std::{
    cell::Cell,
    io,
    marker::PhantomData,
    mem::size_of,
    os::fd::AsRawFd,
    ptr,
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicUsize, Ordering},
    },
};

use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, eventfd, poll},
    fd::OwnedFd,
    io::{Errno, read},
    process::Signal,
};

use crate::{
    error::{Error, ErrorKind},
    linux::process::{PreparedStub, RunGuard, os_error},
};

const ARMED: u8 = 0;
const RELEASED: u8 = 1;
const HANDLED: [libc::c_int; 4] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD];

static CLAIMED: AtomicBool = AtomicBool::new(false);
static STATE: AtomicU8 = AtomicU8::new(ARMED);
static TERM_PENDING: AtomicUsize = AtomicUsize::new(0);
static INT_PENDING: AtomicUsize = AtomicUsize::new(0);
static HUP_PENDING: AtomicUsize = AtomicUsize::new(0);
// Keep the descriptor valid even for a handler still in flight at restoration.
static WAKE: OnceLock<OwnedFd> = OnceLock::new();
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

/// A signal that can abort a start or be forwarded unchanged after release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartSignal {
    Term = 2,
    Int = 3,
    Hup = 4,
}

impl StartSignal {
    const ALL: [Self; 3] = [Self::Term, Self::Int, Self::Hup];

    /// The terminating signal number as reported by a Linux child wait.
    pub const fn number(self) -> i32 {
        match self {
            Self::Term => libc::SIGTERM,
            Self::Int => libc::SIGINT,
            Self::Hup => libc::SIGHUP,
        }
    }

    fn pending(self) -> &'static AtomicUsize {
        match self {
            Self::Term => &TERM_PENDING,
            Self::Int => &INT_PENDING,
            Self::Hup => &HUP_PENDING,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Term => Self::Int,
            Self::Int => Self::Hup,
            Self::Hup => Self::Term,
        }
    }

    /// Deliver this signal to the calling thread. Used by the isolated fixtures
    /// to place handler execution on either side of the release transition.
    #[doc(hidden)]
    pub fn raise(self) -> Result<(), Error> {
        // SAFETY: Each enum variant maps to a valid signal number.
        if unsafe { libc::raise(self.number()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error().into())
        }
    }
}

impl From<StartSignal> for Signal {
    fn from(signal: StartSignal) -> Self {
        match signal {
            StartSignal::Term => Self::TERM,
            StartSignal::Int => Self::INT,
            StartSignal::Hup => Self::HUP,
        }
    }
}

/// The first transition out of `Armed` decides the outcome for this start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateState {
    Armed,
    Aborted(StartSignal),
    Released,
}

impl GateState {
    fn from_word(state: u8) -> Self {
        match state {
            RELEASED => Self::Released,
            value if value == StartSignal::Term as u8 => Self::Aborted(StartSignal::Term),
            value if value == StartSignal::Int as u8 => Self::Aborted(StartSignal::Int),
            value if value == StartSignal::Hup as u8 => Self::Aborted(StartSignal::Hup),
            _ => Self::Armed,
        }
    }
}

extern "C" fn capture(number: libc::c_int) {
    let signal = match number {
        libc::SIGTERM => StartSignal::Term,
        libc::SIGINT => StartSignal::Int,
        libc::SIGHUP => StartSignal::Hup,
        libc::SIGCHLD => {
            notify_waiter();
            return;
        }
        _ => return,
    };
    match STATE.compare_exchange(ARMED, signal as u8, Ordering::Release, Ordering::Relaxed) {
        Ok(_) => {}
        Err(RELEASED) => {
            let _ = signal
                .pending()
                .update(Ordering::Release, Ordering::Relaxed, |count| {
                    count.saturating_add(1)
                });
        }
        Err(_) => return,
    }
    notify_waiter();
}

fn notify_waiter() {
    let fd = WAKE_FD.load(Ordering::Acquire);
    let increment = 1_u64;
    // SAFETY: The installed handler has a process-lifetime non-blocking eventfd
    // and a valid eight-byte input. write is async-signal-safe. Preserve this
    // thread's errno, including when a full eventfd is already readable.
    unsafe {
        let errno = libc::__errno_location();
        let saved = *errno;
        loop {
            let written = libc::write(fd, (&raw const increment).cast(), size_of::<u64>());
            if written != -1 || *errno != libc::EINTR {
                break;
            }
        }
        *errno = saved;
    }
}

/// Own the process-wide TERM, INT, HUP and CHLD dispositions until drop.
///
/// Install before creating the first child. The dedicated supervisor owns
/// these dispositions for the scope of the guard. Install and drop with other
/// threads absent or blocking the managed signals. The guard unblocks the
/// signals on its owner thread and restores that thread's previous mask on
/// drop. The process may claim the guard only once, so handlers already in
/// flight can access the static atomics safely even during restoration.
pub struct StartSignals {
    previous: [Option<libc::sigaction>; HANDLED.len()],
    managed: libc::sigset_t,
    previous_mask: libc::sigset_t,
    wake: &'static OwnedFd,
    next_signal: Cell<StartSignal>,
    on_owner_thread: PhantomData<Rc<()>>,
}

impl StartSignals {
    pub fn install() -> Result<Self, Error> {
        CLAIMED
            .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
            .map_err(|_| Error::new(ErrorKind::Busy))?;
        let wake = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(os_error)?;
        let wake = WAKE.get_or_init(|| wake);
        WAKE_FD.store(wake.as_raw_fd(), Ordering::Release);
        // SAFETY: sigaction's integer fields and mask storage admit zeroes.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = capture as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        // SAFETY: sa_mask provides writable storage for an empty signal set.
        if unsafe { libc::sigemptyset(&mut action.sa_mask) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut managed = action.sa_mask;
        for signal in HANDLED {
            // SAFETY: The set was initialized by sigemptyset and the signal is valid.
            if unsafe { libc::sigaddset(&mut managed, signal) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        let mut guard = Self {
            previous: [None; HANDLED.len()],
            previous_mask: change_mask(libc::SIG_BLOCK, &managed)?,
            managed,
            wake,
            next_signal: Cell::new(StartSignal::Term),
            on_owner_thread: PhantomData,
        };
        for (signal, previous) in HANDLED.into_iter().zip(&mut guard.previous) {
            // SAFETY: Zeroes are valid for the action fields and unused mask storage.
            let mut old = unsafe { std::mem::zeroed() };
            // SAFETY: The pointers refer to initialized input and writable output.
            if unsafe { libc::sigaction(signal, &action, &mut old) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            *previous = Some(old);
        }
        change_mask(libc::SIG_UNBLOCK, &guard.managed)?;
        Ok(guard)
    }

    pub fn state(&self) -> GateState {
        GateState::from_word(STATE.load(Ordering::Acquire))
    }

    /// Spawn a child that waits for `go` on stdin and exits on EOF.
    pub fn spawn_stub(&self, command: std::process::Command) -> Result<PreparedStub<'_>, Error> {
        PreparedStub::spawn(self, command)
    }

    /// Attempt the only transition that allows the caller to send `go`.
    pub(super) fn try_release(&self) -> Result<(), GateState> {
        #[cfg(test)]
        if let Some(result) = transition_test::try_split() {
            return result;
        }
        STATE
            .compare_exchange(ARMED, RELEASED, Ordering::Relaxed, Ordering::Relaxed)
            .map(|_| ())
            .map_err(GateState::from_word)
    }

    /// Forward one pending signal via the held pidfd, rotating through kinds.
    /// A delivery stays pending until the pidfd send succeeds.
    pub fn forward_pending(&self, guard: &RunGuard) -> Result<Option<StartSignal>, Error> {
        let first = self.next_signal.get();
        let second = first.next();
        let signal = [first, second, second.next()]
            .into_iter()
            .find(|signal| signal.pending().load(Ordering::Acquire) != 0);
        if let Some(signal) = signal {
            self.forward(guard, signal)?;
        }
        Ok(signal)
    }

    pub(super) fn forward_pending_batch(&self, guard: &RunGuard) -> Result<(), Error> {
        // Bound each pass to the deliveries observed here. New deliveries
        // keep the notification readable and are handled on the next pass.
        let mut pending = StartSignal::ALL.map(|signal| signal.pending().load(Ordering::Acquire));
        while pending.iter().any(|&count| count != 0) {
            for (signal, count) in StartSignal::ALL.into_iter().zip(&mut pending) {
                if *count != 0 {
                    self.forward(guard, signal)?;
                    *count -= 1;
                }
            }
        }
        Ok(())
    }

    fn forward(&self, guard: &RunGuard, signal: StartSignal) -> Result<(), Error> {
        guard.signal(signal.into())?;
        // Only the owner thread consumes deliveries. Handlers only add them.
        let _ = signal.pending().fetch_sub(1, Ordering::Relaxed);
        self.next_signal.set(signal.next());
        Ok(())
    }

    pub(super) fn clear_notification(&self) -> Result<(), Error> {
        let mut count = [0; size_of::<u64>()];
        loop {
            match read(self.wake, count.as_mut_slice()) {
                Ok(_) | Err(Errno::AGAIN) => return Ok(()),
                Err(Errno::INTR) => continue,
                Err(error) => return Err(os_error(error)),
            }
        }
    }

    pub(super) fn wait_for_notification(&self) -> Result<(), Error> {
        let mut fds = [PollFd::new(self.wake, PollFlags::IN)];
        match poll(&mut fds, None) {
            Ok(_) | Err(Errno::INTR) => Ok(()),
            Err(error) => Err(os_error(error)),
        }
    }
}

impl Drop for StartSignals {
    fn drop(&mut self) {
        let _ = change_mask(libc::SIG_BLOCK, &self.managed);
        for (signal, previous) in HANDLED.into_iter().zip(&self.previous).rev() {
            if let Some(action) = previous {
                // SAFETY: The action came from a successful sigaction call for
                // this signal, and the unused output argument may be null.
                unsafe { libc::sigaction(signal, action, ptr::null_mut()) };
            }
        }
        let _ = change_mask(libc::SIG_SETMASK, &self.previous_mask);
    }
}

#[cfg(test)]
pub(super) use transition_test::signal_after_load;

fn change_mask(how: libc::c_int, mask: &libc::sigset_t) -> Result<libc::sigset_t, Error> {
    // SAFETY: Zeroes are valid for unused mask storage.
    let mut previous = unsafe { std::mem::zeroed() };
    // SAFETY: The input is initialized and the output has sigset_t storage.
    let status = unsafe { libc::pthread_sigmask(how, mask, &mut previous) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status).into());
    }
    Ok(previous)
}

#[cfg(test)]
mod transition_test {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        static PROBE: Cell<Option<(StartSignal, bool)>> = const { Cell::new(None) };
    }

    pub(crate) fn signal_after_load(signal: StartSignal, split: bool) {
        PROBE.set(Some((signal, split)));
    }

    pub(super) fn try_split() -> Option<Result<(), GateState>> {
        let (signal, split) = PROBE.take()?;
        let observed = STATE.load(Ordering::Relaxed);
        assert_eq!(observed, ARMED);
        signal.raise().expect("inject signal after observing Armed");
        assert_eq!(
            GateState::from_word(STATE.load(Ordering::Relaxed)),
            GateState::Aborted(signal)
        );
        if split {
            STATE.store(RELEASED, Ordering::Relaxed);
            Some(Ok(()))
        } else {
            // Continue to the production CAS after the same preload and signal.
            None
        }
    }
}
