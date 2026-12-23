// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The records of background jobs. No other record refers to them, so they are
//! written without waiting for write access.

use serde_json::{Value, json};
use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::jobs::{ClaimedJob, JobFailure, JobKind, JobLogLine, JobStore, JobWork};
use server_domain::ports::objects::CleanupLimit;
use server_domain::record_id::JobId;

use super::{commit_failure, failure, stored};
use crate::pool::Database;

/// The part of the payload that counts for one attempt.
const IGNORE_LIMIT: &str = "ignoreLimit";

fn payload(work: &JobWork) -> String {
    match work {
        JobWork::CleanUpObjects { limit } => match limit {
            CleanupLimit::Respect => json!({}),
            CleanupLimit::Ignore => json!({ IGNORE_LIMIT: true }),
        },
        JobWork::CleanUpSessions => json!({}),
    }
    .to_string()
}

fn work(kind: JobKind, payload: &str) -> Option<JobWork> {
    let payload: Value = serde_json::from_str(payload).ok()?;
    match kind {
        JobKind::CleanUpObjects => Some(JobWork::CleanUpObjects {
            limit: match payload.get(IGNORE_LIMIT) {
                Some(Value::Bool(true)) => CleanupLimit::Ignore,
                _ => CleanupLimit::Respect,
            },
        }),
        JobKind::CleanUpSessions => Some(JobWork::CleanUpSessions),
    }
}

fn error_json(failure: &JobFailure) -> String {
    json!({
        "code": failure.code,
        "title": failure.title,
        "description": failure.description,
    })
    .to_string()
}

impl JobStore for Database {
    fn enqueue<'a>(&'a self, work: &'a JobWork) -> BoxFuture<'a, Result<JobId, StoreError>> {
        Box::pin(async move {
            loop {
                let id = sqlx::query_scalar!(
                    r#"WITH added AS (
                        INSERT INTO jobs (id, kind, key, payload)
                        VALUES (gen_random_uuid(), $1, $2, $3::text::jsonb)
                        ON CONFLICT DO NOTHING RETURNING id
                    )
                    SELECT id::text AS "id!" FROM added
                    UNION ALL SELECT id::text FROM jobs
                        WHERE kind = $1 AND key = $2 AND state IN ('waiting', 'running')
                            AND NOT EXISTS (SELECT 1 FROM added)"#,
                    work.kind().as_str(),
                    work.key(),
                    payload(work),
                )
                .fetch_optional(self.pool())
                .await
                .map_err(failure)?;
                // Without a row, another job was added or ended just now.
                if let Some(id) = id {
                    return stored(JobId::parse(&id));
                }
            }
        })
    }

    fn enqueue_daily<'a>(
        &'a self,
        work: &'a JobWork,
        minute: u16,
    ) -> BoxFuture<'a, Result<Option<JobId>, StoreError>> {
        Box::pin(async move {
            // Compares the last time that the job was due with the last job, or
            // with the migration that created the tables.
            let id = sqlx::query_scalar!(
                r#"INSERT INTO jobs (id, kind, key, payload)
                SELECT gen_random_uuid(), $1, $2, $3::text::jsonb
                FROM (SELECT $4::integer * interval '1 minute' AS time) AS daily
                WHERE (date_trunc('day', now() AT TIME ZONE 'UTC' - time) + time) AT TIME ZONE 'UTC'
                    > coalesce(
                        (SELECT max(created_at) FROM jobs WHERE kind = $1),
                        (SELECT installed_on FROM _sqlx_migrations WHERE version = 5))
                ON CONFLICT DO NOTHING RETURNING id::text AS "id!""#,
                work.kind().as_str(),
                work.key(),
                payload(work),
                i32::from(minute),
            )
            .fetch_optional(self.pool())
            .await
            .map_err(failure)?;
            id.map(|id| stored(JobId::parse(&id))).transpose()
        })
    }

    fn claim(&self, kind: JobKind) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>> {
        Box::pin(async move {
            let interrupted = JobFailure {
                code: "interrupted",
                title: "The job was interrupted",
                description: "The server stopped three times while this job was running.".into(),
            };
            sqlx::query!(
                "UPDATE jobs SET state = 'failed', error = $2::text::jsonb, ended_at = now()
                WHERE kind = $1 AND state = 'running' AND attempts >= 3",
                kind.as_str(),
                error_json(&interrupted),
            )
            .execute(self.pool())
            .await
            .map_err(failure)?;
            // The lock waits for an earlier claim whose answer got lost while
            // the database was still working on it.
            let claimed = sqlx::query!(
                r#"WITH oldest AS (
                    SELECT id, payload FROM jobs
                    WHERE kind = $1 AND state IN ('waiting', 'running') AND attempts < 3
                    ORDER BY created_at, id LIMIT 1 FOR UPDATE
                )
                UPDATE jobs SET state = 'running', attempts = attempts + 1, started_at = now(),
                    payload = jobs.payload - $2::text
                FROM oldest WHERE jobs.id = oldest.id
                RETURNING jobs.id::text AS "id!", attempts, oldest.payload::text AS "payload!""#,
                kind.as_str(),
                IGNORE_LIMIT,
            )
            .fetch_optional(self.pool())
            .await
            .map_err(failure)?;
            claimed
                .map(|row| {
                    Ok(ClaimedJob {
                        id: stored(JobId::parse(&row.id))?,
                        attempt: row.attempts,
                        work: stored(work(kind, &row.payload))?,
                    })
                })
                .transpose()
        })
    }

    fn finish<'a>(
        &'a self,
        job: &'a ClaimedJob,
        log: &'a [JobLogLine],
        result: Result<(), &'a JobFailure>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let mut transaction = self.pool().begin().await.map_err(failure)?;
            let id = job.id.to_string();
            let ended = sqlx::query!(
                "UPDATE jobs SET state = CASE WHEN $3::text IS NULL THEN 'succeeded' ELSE 'failed' END,
                    progress = CASE WHEN $3::text IS NULL THEN 100 ELSE progress END,
                    error = $3::text::jsonb, ended_at = now()
                WHERE id = $1::text::uuid AND attempts = $2 AND state = 'running'",
                id,
                job.attempt,
                result.err().map(error_json),
            )
            .execute(&mut *transaction)
            .await
            .map_err(failure)?;
            if ended.rows_affected() == 0 {
                return Ok(());
            }
            let times: Vec<i64> = log.iter().map(|line| line.at).collect();
            let levels: Vec<String> = log.iter().map(|line| line.level.as_str().into()).collect();
            let messages: Vec<String> = log.iter().map(|line| line.message.clone()).collect();
            sqlx::query!(
                "INSERT INTO job_log_lines (job_id, line, logged_at, level, message)
                SELECT $1::text::uuid, line, timestamptz 'epoch' + at * interval '1 microsecond', level, message
                FROM unnest($2::bigint[], $3::text[], $4::text[])
                    WITH ORDINALITY AS log (at, level, message, line)",
                id,
                &times,
                &levels,
                &messages,
            )
            .execute(&mut *transaction)
            .await
            .map_err(failure)?;
            sqlx::query!(
                "DELETE FROM job_log_lines USING jobs
                WHERE job_id = id AND ended_at < now() - interval '30 days'"
            )
            .execute(&mut *transaction)
            .await
            .map_err(failure)?;
            sqlx::query!("DELETE FROM jobs WHERE ended_at < now() - interval '30 days'")
                .execute(&mut *transaction)
                .await
                .map_err(failure)?;
            transaction.commit().await.map_err(commit_failure)
        })
    }
}
