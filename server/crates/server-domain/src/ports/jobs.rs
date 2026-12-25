// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Background jobs: work that the server does by itself.
//!
//! A job is accepted once its record is committed. From then on it ends as
//! succeeded or failed, also when the server stops in between: the next start
//! runs it again. So whatever a job does must find what an earlier attempt has
//! already done and go on from there.
//!
//! Each kind of job has one worker, which runs one job after the other.

use super::objects::CleanupLimit;
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::record_id::JobId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// Removes stored objects that nothing uses.
    CleanUpObjects,
    /// Removes sessions that have ended, and invitations that have run out.
    CleanUpSessions,
}

impl JobKind {
    pub const ALL: [Self; 2] = [Self::CleanUpObjects, Self::CleanUpSessions];

    /// The name in the database and in the web application.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CleanUpObjects => "cleanup:objects",
            Self::CleanUpSessions => "cleanup:sessions",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

/// What a job is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobWork {
    /// A confirmation to ignore the limit counts for one attempt. An
    /// interrupted job goes on with the limit in place.
    CleanUpObjects {
        limit: CleanupLimit,
    },
    CleanUpSessions,
}

impl JobWork {
    pub const fn kind(&self) -> JobKind {
        match self {
            Self::CleanUpObjects { .. } => JobKind::CleanUpObjects,
            Self::CleanUpSessions => JobKind::CleanUpSessions,
        }
    }

    /// What the job is about, for kinds that can have several open jobs. At
    /// most one job of a kind and key is open.
    pub const fn key(&self) -> &'static str {
        ""
    }
}

/// A job that its worker is to run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimedJob {
    pub id: JobId,
    /// Counts from one.
    pub attempt: i32,
    pub work: JobWork,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobLogLevel {
    Info,
    Warn,
    Error,
}

impl JobLogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Info, Self::Warn, Self::Error]
            .into_iter()
            .find(|level| level.as_str() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLogLine {
    pub at: UnixMicros,
    pub level: JobLogLevel,
    pub message: String,
}

/// Why a job failed, for a person to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailure {
    /// A fixed word for the web application.
    pub code: &'static str,
    pub title: &'static str,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Waiting,
    Running,
    Succeeded,
    Failed,
}

impl JobState {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "waiting" => Some(Self::Waiting),
            "running" => Some(Self::Running),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub const fn has_ended(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }
}

/// A [`JobFailure`] as it was recorded, perhaps by an earlier version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedFailure {
    pub code: String,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSummary {
    pub id: JobId,
    pub kind: JobKind,
    pub state: JobState,
    /// In percent.
    pub progress: u8,
    /// Present when the job failed.
    pub failure: Option<RecordedFailure>,
}

/// A job with a part of its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDetail {
    pub job: JobSummary,
    /// The lines with their numbers, which count from one.
    pub log: Vec<(u32, JobLogLine)>,
    /// There are further lines.
    pub more: bool,
}

/// What the administration can do with jobs. Whoever asks has checked which
/// kinds the caller may see.
pub trait JobControl: Send + Sync {
    /// The open jobs of these kinds, oldest first, and then the last 32 that
    /// ended, latest first.
    fn jobs<'a>(
        &'a self,
        kinds: &'a [JobKind],
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>>;

    /// A job with up to 500 lines of its log after the one with this number.
    fn job(&self, id: JobId, after: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>>;

    /// Starts a job soon, or gives the one of the same kind and key that is
    /// open.
    fn start(&self, work: JobWork) -> BoxFuture<'_, Result<JobId, StoreError>>;
}

/// A server without jobs, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoJobs;

impl JobControl for NoJobs {
    fn jobs<'a>(&'a self, _: &'a [JobKind]) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn job(&self, _: JobId, _: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn start(&self, _: JobWork) -> BoxFuture<'_, Result<JobId, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}

pub trait JobStore: Send + Sync {
    /// See [`JobControl::jobs`].
    fn jobs<'a>(
        &'a self,
        kinds: &'a [JobKind],
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>>;

    /// See [`JobControl::job`].
    fn job(&self, id: JobId, after: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>>;

    /// Adds a job, or gives the one of the same kind and key that is open.
    fn enqueue<'a>(&'a self, work: &'a JobWork) -> BoxFuture<'a, Result<JobId, StoreError>>;

    /// Adds a job that is due every day at the given minute in UTC, if that
    /// time has passed since the last job of the kind. Without an earlier job,
    /// the first time after the upgrade that brought the jobs counts. The
    /// clock of the database decides.
    fn enqueue_daily<'a>(
        &'a self,
        work: &'a JobWork,
        minute: u16,
    ) -> BoxFuture<'a, Result<Option<JobId>, StoreError>>;

    /// Gives the oldest open job of a kind to its worker. Only the worker may
    /// call this, and only while it runs none: a job that is marked as running
    /// is then one that was interrupted, or whose hand-over got lost, and it is
    /// given out again. After three attempts without an end it fails instead.
    fn claim(&self, kind: JobKind) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>>;

    /// Records how an attempt ended, together with its log. If that has been
    /// recorded before, or a later attempt has begun, nothing changes. Also
    /// removes jobs that ended more than 30 days ago.
    fn finish<'a>(
        &'a self,
        job: &'a ClaimedJob,
        log: &'a [JobLogLine],
        result: Result<(), &'a JobFailure>,
    ) -> BoxFuture<'a, Result<(), StoreError>>;
}
