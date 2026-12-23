// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The records of background jobs: none gets lost, none runs twice, and the
//! schedule adds each daily job once.

use server_db::domain::ports::jobs::{
    ClaimedJob, JobFailure, JobKind, JobLogLevel, JobLogLine, JobStore, JobWork,
};
use server_db::domain::ports::objects::CleanupLimit;
use server_db::domain::record_id::JobId;

use super::*;

const KIND: JobKind = JobKind::CleanUpObjects;
const RESPECT: JobWork = JobWork::CleanUpObjects {
    limit: CleanupLimit::Respect,
};
const CONFIRMED: JobWork = JobWork::CleanUpObjects {
    limit: CleanupLimit::Ignore,
};

async fn enqueue(test: &TestDb) -> JobId {
    test.db.enqueue(&RESPECT).await.expect("a job")
}

async fn claim(test: &TestDb) -> Option<ClaimedJob> {
    test.db.claim(KIND).await.expect("a claim")
}

async fn claimed(test: &TestDb) -> ClaimedJob {
    claim(test).await.expect("an open job")
}

async fn succeed(test: &TestDb, job: &ClaimedJob) {
    test.db.finish(job, &[], Ok(())).await.expect("recorded");
}

/// State, attempts and error of all jobs, the oldest first.
async fn states(test: &TestDb) -> Vec<String> {
    test.text_column(
        "SELECT state || ' ' || attempts || ' ' || coalesce(error->>'code', '-') \
         FROM jobs ORDER BY created_at, id",
    )
    .await
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_one_job_of_a_kind_is_open() {
    let test = TestDb::migrated().await;
    assert_eq!(claim(&test).await, None);
    let (first, second) = tokio::join!(test.db.enqueue(&RESPECT), test.db.enqueue(&RESPECT));
    assert!(first.is_ok() && first == second);
    let job = claimed(&test).await;
    assert_eq!((Ok(job.id), job.attempt, job.work), (first, 1, RESPECT));
    assert_eq!(enqueue(&test).await, job.id, "a running job is open");

    succeed(&test, &job).await;
    assert_eq!(claim(&test).await, None, "an ended job does not run again");
    assert_ne!(enqueue(&test).await, job.id);
    assert_eq!(states(&test).await, ["succeeded 1 -", "waiting 0 -"]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_interrupted_job_runs_again_but_not_for_ever() {
    let test = TestDb::migrated().await;
    let id = test.db.enqueue(&CONFIRMED).await.expect("a job");
    // The confirmation counts for one attempt.
    for (attempt, work) in [(1, CONFIRMED), (2, RESPECT), (3, RESPECT)] {
        assert_eq!(claimed(&test).await, ClaimedJob { id, attempt, work });
    }
    assert_eq!(claim(&test).await, None);
    assert_eq!(states(&test).await, ["failed 3 interrupted"]);

    enqueue(&test).await;
    let old = claimed(&test).await;
    let new = claimed(&test).await;
    // An earlier attempt has no say any more, and an end is final.
    succeed(&test, &old).await;
    assert_eq!(states(&test).await[1], "running 2 -");
    succeed(&test, &new).await;
    let failure = JobFailure {
        code: "late",
        title: "Late",
        description: String::new(),
    };
    let late = test.db.finish(&new, &[], Err(&failure)).await;
    assert_eq!(late, Ok(()));
    assert_eq!(states(&test).await[1], "succeeded 2 -");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_end_is_recorded_with_its_log_or_not_at_all() {
    let test = TestDb::migrated().await;
    enqueue(&test).await;
    let job = claimed(&test).await;
    let line = |level, message: &str| JobLogLine {
        at: PAST,
        level,
        message: message.into(),
    };
    let failure = JobFailure {
        code: "example",
        title: "Example",
        description: "\"Quoted\"".into(),
    };
    let refused = [line(JobLogLevel::Info, "no \0 text")];
    assert_eq!(
        test.db.finish(&job, &refused, Err(&failure)).await,
        Err(StoreError::InvalidValue)
    );
    assert_eq!(states(&test).await, ["running 1 -"]);

    let log = [
        line(JobLogLevel::Warn, "first"),
        line(JobLogLevel::Error, "second"),
    ];
    // Old jobs go with their logs when another one ends.
    test.run(
        "WITH old AS (
            INSERT INTO jobs (id, kind, key, payload, state, created_at, started_at, ended_at)
            SELECT gen_random_uuid(), 'other', days, '{}', 'succeeded', at, at, at
            FROM (SELECT days::text, now() - days * interval '1 day' AS at
                FROM unnest(ARRAY[29, 31]) AS days) AS ages
            RETURNING id
        )
        INSERT INTO job_log_lines SELECT id, 1, now(), 'info', '' FROM old",
    )
    .await;
    assert_eq!(test.db.finish(&job, &log, Err(&failure)).await, Ok(()));
    let error = test.text_column("SELECT error::text FROM jobs WHERE state = 'failed'");
    assert_eq!(
        error.await,
        [r#"{"code": "example", "title": "Example", "description": "\"Quoted\""}"#]
    );
    let lines = test.text_column(
        "SELECT concat_ws(' ', key, line, level, extract(year FROM logged_at AT TIME ZONE 'UTC'), \
            message) FROM job_log_lines JOIN jobs ON id = job_id ORDER BY key, line",
    );
    assert_eq!(
        lines.await[..2],
        [" 1 warn 2001 first", " 2 error 2001 second"]
    );
    let old = test.text_column("SELECT key FROM jobs WHERE kind = 'other'");
    assert_eq!(old.await, ["29"]);
    assert_eq!(test.number("SELECT count(*) FROM job_log_lines").await, 3);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_schedule_adds_a_job_once_for_each_time_it_is_due() {
    let test = TestDb::migrated().await;
    // The job is due one hour ago every day.
    let minute = test
        .number(
            "SELECT (extract(epoch FROM (now() - interval '1 hour') AT TIME ZONE 'UTC')::bigint \
             / 60) % 1440",
        )
        .await;
    let minute = u16::try_from(minute).expect("a minute of the day");
    let due = || async {
        test.db
            .enqueue_daily(&RESPECT, minute)
            .await
            .expect("check")
    };
    let upgraded = |hours: u32| {
        format!(
            "UPDATE _sqlx_migrations SET installed_on = now() - interval '{hours} hours' \
             WHERE version = 5"
        )
    };

    assert_eq!(due().await, None, "a new instance waits for the first time");
    test.run(&upgraded(2)).await;
    assert!(due().await.is_some(), "the first time has passed");
    assert_eq!(due().await, None, "the job is open");
    let job = claimed(&test).await;
    succeed(&test, &job).await;
    assert_eq!(due().await, None, "the job has run");

    // The server was off for three days.
    test.run("UPDATE jobs SET created_at = now() - interval '3 days'")
        .await;
    assert!(due().await.is_some());
    let job = claimed(&test).await;
    succeed(&test, &job).await;
    assert_eq!(due().await, None, "one job makes up for all days");

    // A job that a person starts between two times does not replace the next.
    test.run("UPDATE jobs SET created_at = now() - interval '2 hours'")
        .await;
    assert!(due().await.is_some());
    assert_eq!(due().await, None);
}
