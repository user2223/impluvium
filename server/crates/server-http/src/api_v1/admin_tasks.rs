// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/task`: the background jobs, which the web interface calls tasks.
//!
//! `task:read` and `task:start` open the routes. On top of that every kind of job has a right of
//! its own, and a caller without it does not learn that such a job exists.

use std::sync::Arc;

use serde_json::{Value, json};
use server_api_types::contracts::admin_tasks::{
    AdminHistoricalTask, AdminTaskDetail, AdminTaskError, AdminTaskLine, AdminTaskQuery,
    AdminTaskStart, AdminTaskStarted, AdminTaskState, AdminTasks,
};
use server_api_types::enums::TaskGroup;
use server_api_types::json::JsonValue;
use server_api_types::time::Timestamp;
use server_api_types::{ErrorCode, FieldError};
use server_domain::policy::{Decision, Right};
use server_domain::ports::jobs::{
    JobControl, JobKind, JobLogLine, JobState, JobSummary, JobWork, RecordedFailure,
};
use server_domain::ports::objects::CleanupLimit;
use server_domain::principal::Principal;
use server_domain::record_id::JobId;

use super::{JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    Context, Id, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, QueryInput, bind,
};
use crate::registry::{Csrf, Method, ParamType, Route};

type State = Arc<dyn JobControl>;

/// Whether the caller may see and start this kind of job.
fn may_use(principal: &Principal, kind: JobKind) -> bool {
    let right = match kind {
        JobKind::CleanUpObjects | JobKind::CleanUpSessions => "maintenance:read",
    };
    principal
        .rights()
        .contains(Right::new(right).expect("the right is valid"))
}

/// The kinds of jobs whose tasks the caller may read.
pub(super) fn visible_kinds(principal: &Principal) -> Vec<JobKind> {
    if admin_system("task:read").decide(principal) != Decision::Allow {
        return Vec::new();
    }
    JobKind::ALL
        .into_iter()
        .filter(|kind| may_use(principal, *kind))
        .collect()
}

const fn group(kind: JobKind) -> TaskGroup {
    match kind {
        JobKind::CleanUpObjects => TaskGroup::CleanupObjects,
        JobKind::CleanUpSessions => TaskGroup::CleanupSessions,
    }
}

const fn name(kind: JobKind) -> &'static str {
    match kind {
        JobKind::CleanUpObjects => "Clean up objects",
        JobKind::CleanUpSessions => "Clean up sessions",
    }
}

fn error(failure: RecordedFailure) -> AdminTaskError {
    AdminTaskError {
        code: failure.code,
        title: failure.title,
        description: failure.description,
    }
}

crate::endpoint! {
    GetAdminTask {
        state: State,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminTasks>,
        method: Method::Get,
        path: "/api/v1/admin/task",
        policy: admin_system("task:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

fn historical(job: JobSummary) -> AdminHistoricalTask {
    let error = job.failure.map_or(Value::Null, |failure| {
        json!({
            "code": failure.code, "title": failure.title, "description": failure.description,
        })
    });
    AdminHistoricalTask {
        id: job.id.to_string(),
        name: name(job.kind).to_owned(),
        actions: Vec::new(),
        error: JsonValue::new(error).expect("three texts are within the bounds"),
        success: job.state == JobState::Succeeded,
    }
}

async fn overview(
    context: Context<GetAdminTask>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<AdminTasks>, HttpError> {
    let kinds = visible_kinds(context.principal.principal());
    let jobs = context
        .state
        .jobs(&kinds)
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    let (ended, open): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|job| job.state.has_ended());
    Ok(JsonReply(AdminTasks {
        running_tasks: open.iter().map(|job| job.id.to_string()).collect(),
        historical_tasks: ended.into_iter().map(historical).collect(),
        // So far every kind is due once a day.
        daily_tasks: kinds.into_iter().map(group).collect(),
        weekly_tasks: Vec::new(),
        other: Vec::new(),
    }))
}

crate::endpoint! {
    PostAdminTask {
        state: State,
        params: Nothing,
        query: Nothing,
        body: JsonBody<AdminTaskStart>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminTaskStarted>,
        method: Method::Post,
        path: "/api/v1/admin/task",
        policy: admin_system("task:start"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

fn invalid(field: &str, code: &str) -> HttpError {
    HttpError::with_fields(
        ErrorCode::InvalidRequestBody,
        vec![FieldError::new(field, code)],
    )
}

async fn start(
    context: Context<PostAdminTask>,
    (): (),
    (): (),
    body: AdminTaskStart,
) -> Result<JsonReply<AdminTaskStarted>, HttpError> {
    let principal = context.principal.principal();
    // A kind that the caller may not see looks like one that does not exist.
    let kind = JobKind::ALL
        .into_iter()
        .find(|kind| group(*kind) == body.task_group && may_use(principal, *kind))
        .ok_or_else(|| invalid("taskGroup", "not_available"))?;
    let confirmed = body.ignore_limit.unwrap_or(false);
    let work = match kind {
        // The limit is there so that a person looks. A token is no person.
        JobKind::CleanUpObjects if confirmed && !matches!(principal, Principal::Session(_)) => {
            return Err(HttpError::new(ErrorCode::Forbidden));
        }
        JobKind::CleanUpObjects => JobWork::CleanUpObjects {
            limit: if confirmed {
                CleanupLimit::Ignore
            } else {
                CleanupLimit::Respect
            },
        },
        JobKind::CleanUpSessions if confirmed => {
            return Err(invalid("ignoreLimit", "not_available"));
        }
        JobKind::CleanUpSessions => JobWork::CleanUpSessions,
    };
    let id = context
        .state
        .start(work)
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(AdminTaskStarted { id: id.to_string() }))
}

crate::endpoint! {
    GetAdminTaskId {
        state: State,
        params: PathInput<String, Id>,
        query: QueryInput<AdminTaskQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminTaskDetail>,
        method: Method::Get,
        path: "/api/v1/admin/task/{id}",
        policy: admin_system("task:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("after", ParamType::String)],
    }
}

fn line((number, line): (u32, JobLogLine)) -> AdminTaskLine {
    AdminTaskLine {
        line: number,
        time: Timestamp::from_unix_millis(line.at / 1000)
            .or_else(|| Timestamp::from_unix_millis(0))
            .expect("the epoch is in range"),
        level: line.level.as_str().to_owned(),
        message: line.message,
    }
}

async fn detail(
    context: Context<GetAdminTaskId>,
    id: String,
    query: AdminTaskQuery,
    (): (),
) -> Result<JsonReply<AdminTaskDetail>, HttpError> {
    let not_found = || HttpError::new(ErrorCode::NotFound);
    let after = query.after.map_or(Ok(0), |after| after.parse());
    let after = after.map_err(|_| HttpError::new(ErrorCode::InvalidQuery))?;
    let id = JobId::parse(&id).ok_or_else(not_found)?;
    let found = context
        .state
        .job(id, after)
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?
        .filter(|found| may_use(context.principal.principal(), found.job.kind))
        .ok_or_else(not_found)?;
    let job = found.job;
    Ok(JsonReply(AdminTaskDetail {
        id: job.id.to_string(),
        name: name(job.kind).to_owned(),
        task_group: group(job.kind),
        state: match job.state {
            JobState::Waiting => AdminTaskState::Waiting,
            JobState::Running => AdminTaskState::Running,
            JobState::Succeeded => AdminTaskState::Succeeded,
            JobState::Failed => AdminTaskState::Failed,
        },
        progress: job.progress,
        error: job.failure.map(error),
        log: found.log.into_iter().map(line).collect(),
        more: found.more,
    }))
}

pub(super) fn routes(jobs: &State) -> Vec<Route> {
    [
        bind::<GetAdminTask>(Arc::clone(jobs), overview),
        bind::<PostAdminTask>(Arc::clone(jobs), start),
        bind::<GetAdminTaskId>(Arc::clone(jobs), detail),
    ]
    .into_iter()
    .map(|route| route.expect("the route is valid"))
    .collect()
}
