// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The background jobs over HTTP: who sees and starts what.

use std::sync::Mutex;

use serde_json::{Value, json};
use server_domain::ports::StoreError;
use server_domain::ports::jobs::{
    JobControl, JobDetail, JobKind, JobLogLevel, JobLogLine, JobState, JobSummary, JobWork,
    RecordedFailure,
};
use server_domain::ports::objects::CleanupLimit;
use server_domain::record_id::JobId;

use super::*;

const TASKS: &str = "/api/v1/admin/task";
const RUNNING: &str = "60000000-0000-0000-0000-000000000001";
const FAILED: &str = "60000000-0000-0000-0000-000000000002";

fn id(text: &str) -> JobId {
    JobId::parse(text).unwrap()
}

fn summary(text: &str) -> Option<JobSummary> {
    let job = JobSummary {
        id: id(text),
        kind: JobKind::CleanUpObjects,
        state: JobState::Running,
        progress: 0,
        failure: None,
    };
    match text {
        RUNNING => Some(job),
        FAILED => Some(JobSummary {
            state: JobState::Failed,
            failure: Some(RecordedFailure {
                code: "cleanup_held_back".into(),
                title: "Title".into(),
                description: "Text".into(),
            }),
            ..job
        }),
        _ => None,
    }
}

/// One running and one failed cleanup of objects. Remembers what was asked.
#[derive(Default)]
struct FakeJobs {
    away: bool,
    kinds: Mutex<Vec<Vec<JobKind>>>,
    after: Mutex<Vec<u32>>,
    started: Mutex<Vec<JobWork>>,
}

impl FakeJobs {
    fn answer<T>(&self, value: T) -> Result<T, StoreError> {
        if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(value)
        }
    }
}

impl JobControl for FakeJobs {
    fn jobs<'a>(
        &'a self,
        kinds: &'a [JobKind],
    ) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        self.kinds.lock().unwrap().push(kinds.to_vec());
        let jobs = [RUNNING, FAILED].into_iter().filter_map(summary);
        let jobs = jobs.filter(|job| kinds.contains(&job.kind)).collect();
        Box::pin(async move { self.answer(jobs) })
    }

    fn job(&self, id: JobId, after: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        self.after.lock().unwrap().push(after);
        let detail = summary(&id.to_string()).map(|job| JobDetail {
            job,
            log: vec![(
                after + 1,
                JobLogLine {
                    at: 1_767_323_045_678_901,
                    level: JobLogLevel::Warn,
                    message: "A line".into(),
                },
            )],
            more: true,
        });
        Box::pin(async move { self.answer(detail) })
    }

    fn start(&self, work: JobWork) -> BoxFuture<'_, Result<JobId, StoreError>> {
        self.started.lock().unwrap().push(work);
        Box::pin(async { self.answer(id(RUNNING)) })
    }
}

/// The callers of [`table`], and service tokens that hold only a part of the rights.
struct Callers(Table);

impl CredentialPort for Callers {
    fn resolve<'a>(
        &'a self,
        credential: &'a Credential,
    ) -> BoxFuture<'a, Result<Principal, CredentialError>> {
        let rights: &[&'static str] = match credential.secret() {
            "service" => &["task:read", "task:start", "maintenance:read"],
            "service-other" => &["task:read", "task:start"],
            _ => return self.0.resolve(credential),
        };
        let principal = token(rights, role_rights(Role::Admin));
        Box::pin(async move { Ok(principal) })
    }
}

fn app(jobs: &Arc<FakeJobs>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(Callers(table())),
    );
    let registry = built_with(&Services {
        jobs: Arc::clone(jobs) as Arc<dyn JobControl>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn get(app: &Router, path: &str, credential: (&str, String)) -> (u16, Value) {
    let reply = send(app, "GET", path, &[credential]);
    let body = serde_json::from_slice(&reply.body).unwrap();
    (reply.status.as_u16(), body)
}

fn start(app: &Router, credential: (&str, String), body: &Value) -> (u16, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(TASKS)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN)
        .header(credential.0, credential.1)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let reply = receive(app, request);
    (
        reply.status.as_u16(),
        serde_json::from_slice(&reply.body).unwrap(),
    )
}

#[test]
fn the_overview_has_open_and_ended_tasks_of_the_kinds_that_the_caller_may_see() {
    let jobs = Arc::new(FakeJobs::default());
    let app = app(&jobs);
    for credential in [cookie("admin"), bearer("service")] {
        assert_eq!(
            get(&app, TASKS, credential),
            (
                200,
                json!({
                    "runningTasks": [RUNNING],
                    "historicalTasks": [{
                        "id": FAILED, "name": "Clean up objects", "actions": [], "success": false,
                        "error": { "code": "cleanup_held_back", "title": "Title", "description": "Text" },
                    }],
                    "dailyTasks": ["cleanup:objects", "cleanup:sessions"],
                    "weeklyTasks": [], "other": [],
                })
            )
        );
    }
    assert_eq!(
        get(&app, TASKS, bearer("service-other")),
        (
            200,
            json!({
                "runningTasks": [], "historicalTasks": [],
                "dailyTasks": [], "weeklyTasks": [], "other": [],
            })
        )
    );
    assert_eq!(jobs.kinds.lock().unwrap().last(), Some(&vec![]));
}

#[test]
fn a_task_shows_its_log_after_the_given_line() {
    let jobs = Arc::new(FakeJobs::default());
    let app = app(&jobs);
    let path = format!("{TASKS}/{FAILED}");
    let line = json!({
        "line": 501, "time": "2026-01-02T03:04:05.678Z", "level": "warn", "message": "A line",
    });
    assert_eq!(
        get(&app, &format!("{path}?after=500"), cookie("admin")),
        (
            200,
            json!({
                "id": FAILED, "name": "Clean up objects", "taskGroup": "cleanup:objects",
                "state": "failed", "progress": 0, "more": true, "log": [line],
                "error": { "code": "cleanup_held_back", "title": "Title", "description": "Text" },
            })
        )
    );
    let running = get(&app, &format!("{TASKS}/{RUNNING}"), cookie("admin")).1;
    assert_eq!(
        (&running["state"], &running["error"]),
        (&json!("running"), &Value::Null)
    );
    assert_eq!(*jobs.after.lock().unwrap(), [500, 0]);

    // Who may not see the kind learns nothing, not even that there is such a task.
    let unknown = "60000000-0000-0000-0000-000000000009";
    for (path, credential, status, code) in [
        (path.clone(), bearer("service-other"), 404, "not_found"),
        (
            format!("{TASKS}/{unknown}"),
            cookie("admin"),
            404,
            "not_found",
        ),
        (format!("{TASKS}/x"), cookie("admin"), 404, "not_found"),
        (
            format!("{path}?after=x"),
            cookie("admin"),
            400,
            "invalid_query",
        ),
    ] {
        let (answered, body) = get(&app, &path, credential);
        assert_eq!((answered, &body["code"]), (status, &json!(code)), "{path}");
    }
}

#[test]
fn only_a_person_confirms_a_cleanup_beyond_the_limit() {
    let jobs = Arc::new(FakeJobs::default());
    let app = app(&jobs);
    let plain = json!({ "taskGroup": "cleanup:objects" });
    let confirmed = json!({ "taskGroup": "cleanup:objects", "ignoreLimit": true });
    let sessions = json!({ "taskGroup": "cleanup:sessions" });
    for (credential, body) in [
        (cookie("admin"), &plain),
        (bearer("service"), &plain),
        (cookie("admin"), &confirmed),
        (bearer("service"), &sessions),
    ] {
        assert_eq!(
            start(&app, credential, body),
            (200, json!({ "id": RUNNING }))
        );
    }
    let cleanup = |limit| JobWork::CleanUpObjects { limit };
    assert_eq!(
        *jobs.started.lock().unwrap(),
        [
            cleanup(CleanupLimit::Respect),
            cleanup(CleanupLimit::Respect),
            cleanup(CleanupLimit::Ignore),
            JobWork::CleanUpSessions,
        ]
    );

    for (credential, body, status, code) in [
        (bearer("service"), confirmed, 403, "forbidden"),
        (bearer("service-other"), plain, 400, "invalid_request_body"),
        (
            cookie("admin"),
            json!({ "taskGroup": "cleanup:sessions", "ignoreLimit": true }),
            400,
            "invalid_request_body",
        ),
        (
            cookie("admin"),
            json!({ "taskGroup": "import:game" }),
            400,
            "invalid_request_body",
        ),
    ] {
        let (answered, answer) = start(&app, credential, &body);
        assert_eq!(
            (answered, &answer["code"]),
            (status, &json!(code)),
            "{body}"
        );
    }
    assert_eq!(jobs.started.lock().unwrap().len(), 4);
}

#[test]
fn a_database_that_is_away_is_no_missing_task() {
    let jobs = Arc::new(FakeJobs {
        away: true,
        ..FakeJobs::default()
    });
    let app = app(&jobs);
    for path in [TASKS.to_owned(), format!("{TASKS}/{FAILED}")] {
        assert_eq!(get(&app, &path, cookie("admin")).0, 503, "{path}");
    }
    let body = json!({ "taskGroup": "cleanup:objects" });
    assert_eq!(start(&app, cookie("admin"), &body).0, 503);
}
