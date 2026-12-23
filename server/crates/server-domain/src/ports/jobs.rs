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
    /// Removes sessions that have ended.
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

pub trait JobStore: Send + Sync {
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
