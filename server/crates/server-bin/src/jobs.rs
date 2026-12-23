// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Runs the background jobs: one worker for each kind, and the daily schedule.
//!
//! A worker holds no database connection while a job runs. When the server
//! stops, nothing waits for a job: it stays marked as running, and the next
//! start takes it up again.

mod cleanup;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::SessionCleanup;
use server_domain::ports::jobs::{
    ClaimedJob, JobControl, JobDetail, JobFailure, JobKind, JobLogLevel, JobLogLine, JobStore,
    JobSummary, JobWork,
};
use server_domain::ports::objects::{CleanupLimit, ObjectCleanup};
use server_domain::record_id::JobId;
use server_http::api_v1::events::{Events, Hint};
use tokio::sync::watch;

use crate::logging::Level;
use crate::start::Console;

/// The jobs that are due every day, with the minute of the day in UTC.
const DAILY: [(JobWork, u16); 2] = [
    (
        JobWork::CleanUpObjects {
            limit: CleanupLimit::Respect,
        },
        3 * 60,
    ),
    (JobWork::CleanUpSessions, 3 * 60),
];

/// The most lines a job keeps, and the most bytes of one line.
const MAX_LINES: usize = 5_000;
const MAX_LINE_BYTES: usize = 4 * 1024;

/// How often things happen. Tests are in more of a hurry.
#[derive(Clone, Copy)]
struct Pace {
    /// Between two looks at the schedule.
    check: Duration,
    /// After the first failure of the database. Doubles with each further one.
    retry: Duration,
    longest_retry: Duration,
}

const PACE: Pace = Pace {
    check: Duration::from_secs(600),
    retry: Duration::from_secs(1),
    longest_retry: Duration::from_secs(60),
};

pub(crate) struct Jobs {
    store: Arc<dyn JobStore>,
    cleanup: Arc<dyn ObjectCleanup>,
    sessions: Arc<dyn SessionCleanup>,
    /// Told about every change, once it is committed.
    events: Arc<Events>,
    console: Console,
    pace: Pace,
    /// Tells the workers that there may be something to do.
    wake: watch::Sender<()>,
    stopped: AtomicBool,
}

impl Jobs {
    pub(crate) fn new(
        store: Arc<dyn JobStore>,
        cleanup: Arc<dyn ObjectCleanup>,
        sessions: Arc<dyn SessionCleanup>,
        events: Arc<Events>,
        console: Console,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            cleanup,
            sessions,
            events,
            console,
            pace: PACE,
            wake: watch::Sender::new(()),
            stopped: AtomicBool::new(false),
        })
    }

    /// Starts the workers and the schedule. They end with the runtime.
    pub(crate) fn start(self: &Arc<Self>) {
        for kind in JobKind::ALL {
            tokio::spawn(Arc::clone(self).work(kind));
        }
        tokio::spawn(Arc::clone(self).keep_schedule());
    }

    /// No other job begins from now on.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Adds the daily jobs when they are due, and wakes the workers every time:
    /// a job whose addition got no answer has not woken any.
    async fn keep_schedule(self: Arc<Self>) {
        loop {
            tokio::time::sleep(self.pace.check).await;
            if self.is_stopped() {
                return;
            }
            for (work, minute) in &DAILY {
                let kind = work.kind();
                match self.store.enqueue_daily(work, *minute).await {
                    Ok(Some(id)) => self.events.send(Hint::Job(id, kind)),
                    Ok(None) => {}
                    Err(error) => self.warn(&format!(
                        "could not check whether {} is due: {error}",
                        kind.as_str()
                    )),
                }
            }
            self.wake.send_replace(());
        }
    }

    async fn work(self: Arc<Self>, kind: JobKind) {
        let mut wake = self.wake.subscribe();
        loop {
            while let Some(job) = self.claim(kind).await {
                self.run(&job).await;
            }
            if self.is_stopped() || wake.changed().await.is_err() {
                return;
            }
        }
    }

    /// The next job. A failed claim is simply repeated: if the job had been
    /// handed over after all, it is handed over again.
    async fn claim(&self, kind: JobKind) -> Option<ClaimedJob> {
        let mut pause = self.pace.retry;
        while !self.is_stopped() {
            match self.store.claim(kind).await {
                Ok(job) => {
                    if let Some(job) = &job {
                        self.events.send(Hint::Job(job.id, kind));
                    }
                    // The next start takes up a job that came too late.
                    return job.filter(|_| !self.is_stopped());
                }
                Err(error) => {
                    self.warn(&format!("could not read the next job: {error}"));
                    self.wait(&mut pause).await;
                }
            }
        }
        None
    }

    async fn run(&self, job: &ClaimedJob) {
        let log = JobLog {
            kind: job.work.kind(),
            console: self.console.clone(),
            lines: Arc::default(),
        };
        let mut result = {
            let (work, log) = (job.work, log.clone());
            let (cleanup, sessions) = (Arc::clone(&self.cleanup), Arc::clone(&self.sessions));
            // A task of its own, so that a panic ends only this job.
            tokio::spawn(async move {
                match work {
                    JobWork::CleanUpObjects { limit } => {
                        cleanup::clean_up_objects(cleanup.as_ref(), limit, &log).await
                    }
                    JobWork::CleanUpSessions => {
                        cleanup::clean_up_sessions(sessions.as_ref(), &log).await
                    }
                }
            })
            .await
            .unwrap_or_else(|_| {
                Err(JobFailure {
                    code: "internal_error",
                    title: "The job ended unexpectedly",
                    description: "This is an error in the server. Its log has the details.".into(),
                })
            })
        };
        let mut lines = log.lines();
        match &result {
            Ok(()) => self.info(&format!("{} succeeded", job.work.kind().as_str())),
            Err(failure) => self.warn(&format!(
                "{} failed: {}. {}",
                job.work.kind().as_str(),
                failure.title,
                failure.description
            )),
        }

        let mut pause = self.pace.retry;
        while let Err(error) = self
            .store
            .finish(job, &lines, result.as_ref().copied())
            .await
        {
            self.warn(&format!("could not record the end of a job: {error}"));
            if !matches!(
                error,
                StoreError::Unavailable | StoreError::OutcomeUnknown | StoreError::Conflict
            ) {
                // The database refuses the content and gets one that it takes.
                lines.clear();
                result = Err(JobFailure {
                    code: "not_recorded",
                    title: "The result could not be saved",
                    description: "The job ended. The log of the server shows how.".into(),
                });
            }
            self.wait(&mut pause).await;
        }
        self.events.send(Hint::Job(job.id, job.work.kind()));
    }

    async fn wait(&self, pause: &mut Duration) {
        tokio::time::sleep(*pause).await;
        *pause = (*pause * 2).min(self.pace.longest_retry);
    }

    fn info(&self, message: &str) {
        self.console.log(Level::Info, &format!("jobs: {message}"));
    }

    fn warn(&self, message: &str) {
        self.console.log(Level::Warn, &format!("jobs: {message}"));
    }
}

impl JobControl for Jobs {
    fn jobs<'a>(
        &'a self,
        kinds: &'a [JobKind],
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        self.store.jobs(kinds)
    }

    fn job(&self, id: JobId, after: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        self.store.job(id, after)
    }

    fn start(&self, work: JobWork) -> BoxFuture<'_, Result<JobId, StoreError>> {
        Box::pin(async move {
            let added = self.store.enqueue(&work).await;
            if let Ok(id) = added {
                self.events.send(Hint::Job(id, work.kind()));
            }
            // Also without an answer: the job may be there.
            self.wake.send_replace(());
            added
        })
    }
}

/// The log of one attempt. Every line also goes to the log of the server.
#[derive(Clone)]
struct JobLog {
    kind: JobKind,
    console: Console,
    lines: Arc<Mutex<Vec<JobLogLine>>>,
}

impl JobLog {
    fn add(&self, level: JobLogLevel, text: &str) {
        let console_level = match level {
            JobLogLevel::Info => Level::Info,
            JobLogLevel::Warn => Level::Warn,
            JobLogLevel::Error => Level::Error,
        };
        let text = &text[..text.floor_char_boundary(MAX_LINE_BYTES)];
        self.console
            .log(console_level, &format!("{}: {text}", self.kind.as_str()));
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        let (level, message) = match lines.len() {
            ..MAX_LINES => (level, text),
            MAX_LINES => (
                JobLogLevel::Warn,
                "The other lines are only in the log of the server.",
            ),
            _ => return,
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        lines.push(JobLogLine {
            at: now.map_or(0, |now| i64::try_from(now.as_micros()).unwrap_or(i64::MAX)),
            level,
            message: message.to_owned(),
        });
    }

    fn lines(&self) -> Vec<JobLogLine> {
        std::mem::take(&mut self.lines.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[cfg(test)]
mod tests;
