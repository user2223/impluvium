// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Write access to the records of this instance.
//!
//! Ordinary writers share access. A permanent deletion takes it exclusively: it
//! waits for the writers that are under way, and later ones wait for it. This
//! covers the one server process that owns the database. SQL sent to the
//! database by other means does not take part.
//!
//! Access comes first, before a database connection and before any row lock. A
//! task that waits here therefore holds nothing that a running writer needs.

use std::sync::Arc;

use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

#[derive(Clone, Default)]
pub(crate) struct WriteAccess(Arc<RwLock<()>>);

/// Held for as long as a write transaction lasts.
pub(crate) enum WritePermit {
    Shared { _guard: OwnedRwLockReadGuard<()> },
    Exclusive { _guard: OwnedRwLockWriteGuard<()> },
}

impl WriteAccess {
    pub(crate) async fn shared(&self) -> WritePermit {
        WritePermit::Shared {
            _guard: Arc::clone(&self.0).read_owned().await,
        }
    }

    pub(crate) async fn exclusive(&self) -> WritePermit {
        WritePermit::Exclusive {
            _guard: Arc::clone(&self.0).write_owned().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn poll<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn exclusive_access_waits_for_writers_and_goes_before_later_ones() {
        let access = WriteAccess::default();
        let Poll::Ready(first) = poll(pin!(access.shared())) else {
            panic!("free access is granted at once");
        };
        let Poll::Ready(second) = poll(pin!(access.clone().shared())) else {
            panic!("writers share access");
        };

        let mut exclusive = pin!(access.exclusive());
        assert!(poll(exclusive.as_mut()).is_pending());
        let mut later = pin!(access.shared());
        assert!(poll(later.as_mut()).is_pending());

        drop(first);
        assert!(poll(exclusive.as_mut()).is_pending());
        drop(second);
        let Poll::Ready(held) = poll(exclusive.as_mut()) else {
            panic!("the last writer has finished");
        };
        assert!(poll(later.as_mut()).is_pending());
        drop(held);
        assert!(poll(later.as_mut()).is_ready());
    }
}
