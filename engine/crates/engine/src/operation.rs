// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Supervised work on a caller-owned runtime.

use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    runtime::Handle,
    sync::{Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
};
pub use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::{
    Error, Result,
    events::{Event, Notice, Outcome, Progress},
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

pub fn checkpoint(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(())
}

#[derive(Clone)]
pub struct BlockingPool {
    handle: Handle,
    workers: Arc<Semaphore>,
    admission: Arc<Semaphore>,
}

impl BlockingPool {
    /// Share a pool across operations on the supplied runtime. The queued
    /// limit counts jobs waiting for a worker, in addition to active jobs.
    pub fn new(handle: Handle, workers: NonZeroUsize, queued: usize) -> Result<Self> {
        let capacity = workers
            .get()
            .checked_add(queued)
            .filter(|&capacity| capacity <= Semaphore::MAX_PERMITS)
            .ok_or(Error::InvalidMetadata("invalid blocking pool capacity"))?;
        Ok(Self {
            handle,
            workers: Arc::new(Semaphore::new(workers.get())),
            admission: Arc::new(Semaphore::new(capacity)),
        })
    }

    /// The caller keeps the runtime alive until the operation joins. Use the
    /// supplied context for file work and await all other associated tasks.
    pub fn start<F, Fut>(
        &self,
        event_capacity: NonZeroUsize,
        parent_cancel: &CancellationToken,
        work: F,
    ) -> Result<Operation>
    where
        F: FnOnce(OperationContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Outcome>> + Send + 'static,
    {
        let capacity = event_capacity
            .get()
            .checked_add(1)
            .filter(|&capacity| capacity <= Semaphore::MAX_PERMITS)
            .ok_or(Error::InvalidMetadata("invalid event capacity"))?;
        let (emit, events) = mpsc::channel(capacity);
        let terminal = emit
            .clone()
            .try_reserve_owned()
            .map_err(|_| Error::TaskFailed)?;
        let (report, progress) = watch::channel(None);
        let cancel = parent_cancel.child_token();
        let state = Arc::new(State {
            pool: self.clone(),
            cancel: cancel.clone(),
            sealed: CancellationToken::new(),
            dispatch: Mutex::new(Dispatch {
                terminal: Some(terminal),
                report: Some(report),
                last_progress: None,
            }),
            emit,
            tracker: TaskTracker::new(),
            blocking_failed: AtomicBool::new(false),
            unobserved_failure: Mutex::new(None),
            resumable: AtomicBool::new(false),
        });
        let handle = self.handle.clone();
        let completion = self.handle.spawn(async move {
            let context = OperationContext {
                state: Arc::clone(&state),
            };
            let result = handle
                .spawn(async move {
                    context.checkpoint()?;
                    work(context).await
                })
                .await
                .unwrap_or(Err(Error::TaskFailed));
            state.finish(result).await
        });
        Ok(Operation {
            events,
            progress: ProgressUpdates { receiver: progress },
            cancel,
            completion: Some(completion),
        })
    }
}

struct State {
    pool: BlockingPool,
    cancel: CancellationToken,
    sealed: CancellationToken,
    dispatch: Mutex<Dispatch>,
    emit: mpsc::Sender<Event>,
    tracker: TaskTracker,
    blocking_failed: AtomicBool,
    unobserved_failure: Mutex<Option<Error>>,
    resumable: AtomicBool,
}

struct Dispatch {
    terminal: Option<mpsc::OwnedPermit<Event>>,
    report: Option<watch::Sender<Option<Progress>>>,
    last_progress: Option<Instant>,
}

struct BlockingFailure {
    error: Arc<Mutex<Option<Error>>>,
    observed: oneshot::Sender<()>,
}

impl BlockingFailure {
    fn observe(self) -> Error {
        let error = self
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or(Error::TaskFailed);
        let _ = self.observed.send(());
        error
    }
}

impl State {
    async fn finish(&self, result: Result<Outcome>) -> Outcome {
        if result.as_ref().is_err() || result.as_ref().is_ok_and(|outcome| !outcome.is_ok()) {
            self.cancel.cancel();
        }
        self.sealed.cancel();
        {
            let _dispatch = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = self.tracker.close();
        }
        self.tracker.wait().await;
        let resumable = self.resumable.load(Ordering::Acquire);
        let mut outcome = result.unwrap_or_else(|error| Outcome::failure(&error, resumable));
        if self.blocking_failed.load(Ordering::Acquire) {
            outcome = Outcome::failure(&Error::TaskFailed, resumable);
        } else if outcome.is_ok()
            && let Some(error) = self
                .unobserved_failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        {
            outcome = Outcome::failure(&error, resumable);
        }
        let mut dispatch = self.dispatch.lock().unwrap_or_else(PoisonError::into_inner);
        drop(dispatch.report.take());
        if let Some(terminal) = dispatch.terminal.take() {
            drop(terminal.send(Event::Result(outcome.clone())));
        }
        outcome
    }
}

pub struct Operation {
    events: mpsc::Receiver<Event>,
    progress: ProgressUpdates,
    cancel: CancellationToken,
    completion: Option<JoinHandle<Outcome>>,
}

impl Operation {
    /// Receive the next discrete event. Receiving the terminal event closes
    /// the stream.
    pub async fn next_event(&mut self) -> Option<Event> {
        let event = self.events.recv().await;
        if matches!(event, Some(Event::Result(_))) {
            self.events.close();
        }
        event
    }

    pub fn close_events(&mut self) {
        self.events.close();
    }

    pub fn progress(&self) -> ProgressUpdates {
        self.progress.clone()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Join without requiring an event consumer. Drain events before calling
    /// join if the discrete notices are needed.
    pub async fn join(mut self) -> Outcome {
        self.events.close();
        match self.completion.take() {
            Some(completion) => completion
                .await
                .unwrap_or_else(|_| Outcome::failure(&Error::TaskFailed, false)),
            None => Outcome::failure(&Error::TaskFailed, false),
        }
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A subscription to the latest progress. Each snapshot is owned.
#[derive(Clone)]
pub struct ProgressUpdates {
    receiver: watch::Receiver<Option<Progress>>,
}

impl ProgressUpdates {
    /// Read the current snapshot without waiting for a change.
    pub fn latest(&self) -> Option<Progress> {
        self.receiver.borrow().clone()
    }

    /// Wait for a new snapshot, or return `None` once the operation has
    /// completed and the final snapshot has been seen.
    pub async fn changed(&mut self) -> Option<Progress> {
        self.receiver.changed().await.ok()?;
        self.receiver.borrow_and_update().clone()
    }
}

pub struct OperationContext {
    state: Arc<State>,
}

impl OperationContext {
    pub fn checkpoint(&self) -> Result<()> {
        checkpoint(&self.state.cancel)
    }

    /// Set once the operation has durable state that a later invocation can resume.
    pub fn mark_resumable(&self) {
        self.state.resumable.store(true, Ordering::Release);
    }

    /// Wait for room in the notice queue while a reader is present. The
    /// reserved terminal slot is independent of this backpressure.
    pub async fn notice(&self, notice: Notice) -> Result<()> {
        let state = &self.state;
        let permit = tokio::select! {
            biased;
            () = state.cancel.cancelled() => return Err(Error::Cancelled),
            () = state.sealed.cancelled() => return Err(Error::Cancelled),
            permit = state.emit.reserve() => permit,
        };
        if let Ok(permit) = permit {
            let _dispatch = state.dispatch.lock().map_err(|_| Error::TaskFailed)?;
            self.checkpoint()?;
            checkpoint(&state.sealed)?;
            permit.send(Event::Notice(notice));
        }
        Ok(())
    }

    /// Replace the latest progress at most once in any 250 ms interval.
    pub fn progress(&self, progress: Progress) -> Result<()> {
        let state = &self.state;
        let mut dispatch = state.dispatch.lock().map_err(|_| Error::TaskFailed)?;
        self.checkpoint()?;
        checkpoint(&state.sealed)?;
        let now = Instant::now();
        if dispatch
            .last_progress
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL)
            && let Some(report) = &dispatch.report
        {
            let _ = report.send_replace(Some(progress));
            dispatch.last_progress = Some(Instant::now());
        }
        Ok(())
    }

    /// Admit a file job without waiting for space in the bounded queue.
    /// Check the token between steps in a multi-step blocking job.
    pub async fn blocking<R, F>(&self, work: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&CancellationToken) -> Result<R> + Send + 'static,
    {
        self.checkpoint()?;
        let state = Arc::clone(&self.state);
        let admission = Arc::clone(&state.pool.admission)
            .try_acquire_owned()
            .map_err(|_| Error::BlockingQueueFull)?;
        let activity = {
            let _dispatch = state.dispatch.lock().map_err(|_| Error::TaskFailed)?;
            self.checkpoint()?;
            checkpoint(&state.sealed)?;
            state.tracker.token()
        };
        let (send, receive) = oneshot::channel();
        let handle = state.pool.handle.clone();
        drop(handle.spawn(async move {
            let result = state.run_blocking(work).await;
            drop(admission);
            match result {
                Ok(value) => {
                    let _ = send.send(Ok(value));
                }
                Err(error) => state.deliver_blocking_failure(send, error).await,
            }
            drop(activity);
        }));
        receive
            .await
            .map_err(|_| Error::TaskFailed)?
            .map_err(BlockingFailure::observe)
    }
}

impl State {
    async fn deliver_blocking_failure<R>(
        &self,
        send: oneshot::Sender<std::result::Result<R, BlockingFailure>>,
        error: Error,
    ) {
        let error = Arc::new(Mutex::new(Some(error)));
        let (observed, acknowledgment) = oneshot::channel();
        let failure = BlockingFailure {
            error: Arc::clone(&error),
            observed,
        };
        if send.send(Err(failure)).is_ok() {
            // Sending alone does not mean the caller polled the result.
            tokio::select! {
                biased;
                _ = acknowledgment => {}
                () = self.sealed.cancelled() => {}
            }
        }
        if let Some(error) = error.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = self
                .unobserved_failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(error);
        }
    }

    async fn run_blocking<R, F>(&self, work: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&CancellationToken) -> Result<R> + Send + 'static,
    {
        let worker = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Error::Cancelled),
            permit = Arc::clone(&self.pool.workers).acquire_owned() => {
                permit.map_err(|_| Error::TaskFailed)?
            }
        };
        let cancel = self.cancel.clone();
        let result = self
            .pool
            .handle
            .spawn_blocking(move || {
                let _worker = worker;
                checkpoint(&cancel)?;
                work(&cancel)
            })
            .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                self.blocking_failed.store(true, Ordering::Release);
                Err(Error::TaskFailed)
            }
        }
    }
}
