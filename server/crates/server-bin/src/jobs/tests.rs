// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::MutexGuard;
use std::time::Instant;

use server_domain::credential::BoxFuture;
use server_domain::ports::objects::{CleanupReport, Listing, ObjectError};
use server_domain::record_id::JobId;

use super::*;
use crate::config::LogFormat;

const RESPECT: JobWork = JobWork::CleanUpObjects {
    limit: CleanupLimit::Respect,
};

type Ending = (Vec<JobLogLine>, Result<(), JobFailure>);

/// One open job after the other, and answers that fail on request.
#[derive(Default)]
struct Script {
    /// The kind of all jobs. The cleanup of objects if nothing else is said.
    kind: Option<JobKind>,
    waiting: usize,
    running: bool,
    attempts: i32,
    ended: Vec<Ending>,
    enqueue_failures: VecDeque<StoreError>,
    claim_failures: VecDeque<StoreError>,
    finish_failures: VecDeque<StoreError>,
    schedule_checks: usize,
    due: bool,
}

#[derive(Default)]
struct FakeStore(Mutex<Script>);

impl FakeStore {
    fn with(script: Script) -> Arc<Self> {
        Arc::new(Self(Mutex::new(script)))
    }

    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap()
    }
}

impl JobStore for FakeStore {
    fn jobs<'a>(&'a self, _: &'a [JobKind]) -> BoxFuture<'a, Result<Vec<JobSummary>, StoreError>> {
        unreachable!("only the web application reads jobs")
    }

    fn job(&self, _: JobId, _: u32) -> BoxFuture<'_, Result<Option<JobDetail>, StoreError>> {
        unreachable!("only the web application reads jobs")
    }

    fn enqueue<'a>(&'a self, work: &'a JobWork) -> BoxFuture<'a, Result<JobId, StoreError>> {
        assert_eq!(*work, RESPECT);
        let mut script = self.script();
        script.waiting += 1;
        let failure = script.enqueue_failures.pop_front();
        Box::pin(async move { failure.map_or(Ok(id()), Err) })
    }

    fn enqueue_daily<'a>(
        &'a self,
        work: &'a JobWork,
        minute: u16,
    ) -> BoxFuture<'a, Result<Option<JobId>, StoreError>> {
        assert_eq!(minute, 180);
        if *work == JobWork::CleanUpSessions {
            return Box::pin(async { Ok(None) });
        }
        assert_eq!(*work, RESPECT);
        let mut script = self.script();
        script.schedule_checks += 1;
        let due = std::mem::take(&mut script.due);
        script.waiting += usize::from(due);
        Box::pin(async move { Ok(due.then(id)) })
    }

    fn claim(&self, kind: JobKind) -> BoxFuture<'_, Result<Option<ClaimedJob>, StoreError>> {
        let mut script = self.script();
        if kind != script.kind.unwrap_or(JobKind::CleanUpObjects) {
            return Box::pin(async { Ok(None) });
        }
        if !script.running && script.waiting > 0 {
            script.waiting -= 1;
            script.running = true;
            script.attempts = 0;
        }
        let answer = if script.running {
            script.attempts += 1;
            Some(ClaimedJob {
                id: id(),
                attempt: script.attempts,
                work: match kind {
                    JobKind::CleanUpObjects => RESPECT,
                    JobKind::CleanUpSessions => JobWork::CleanUpSessions,
                },
            })
        } else {
            None
        };
        let failure = script.claim_failures.pop_front();
        Box::pin(async move { failure.map_or(Ok(answer), Err) })
    }

    fn finish<'a>(
        &'a self,
        job: &'a ClaimedJob,
        log: &'a [JobLogLine],
        result: Result<(), &'a JobFailure>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        let mut script = self.script();
        let failure = script.finish_failures.pop_front();
        if failure.is_none() {
            assert!(script.running && script.attempts == job.attempt);
            script.running = false;
            script
                .ended
                .push((log.to_vec(), result.map_err(Clone::clone)));
        }
        Box::pin(async move { failure.map_or(Ok(()), Err) })
    }
}

fn id() -> JobId {
    JobId::parse("60000000-0000-0000-0000-000000000001").unwrap()
}

/// What each cleanup answers, `None` for a panic. Without an answer left, a
/// cleanup never ends.
#[derive(Default)]
struct FakeCleanup {
    answers: Mutex<VecDeque<Option<Result<CleanupReport, ObjectError>>>>,
    runs: Mutex<usize>,
}

impl FakeCleanup {
    fn answering(
        answers: impl IntoIterator<Item = Option<Result<CleanupReport, ObjectError>>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.into_iter().collect()),
            runs: Mutex::default(),
        })
    }

    fn runs(&self) -> usize {
        *self.runs.lock().unwrap()
    }
}

impl ObjectCleanup for FakeCleanup {
    fn clean_up(&self, limit: CleanupLimit) -> BoxFuture<'_, Result<CleanupReport, ObjectError>> {
        assert_eq!(limit, CleanupLimit::Respect);
        *self.runs.lock().unwrap() += 1;
        let answer = self.answers.lock().unwrap().pop_front();
        Box::pin(async move {
            match answer {
                Some(answer) => answer.expect("a test wants this panic"),
                None => std::future::pending().await,
            }
        })
    }
}

struct FakeSessions(Mutex<VecDeque<Result<u64, StoreError>>>);

impl SessionCleanup for FakeSessions {
    fn remove_ended_sessions(&self) -> BoxFuture<'_, Result<u64, StoreError>> {
        let answer = self.0.lock().unwrap().pop_front();
        Box::pin(async move { answer.expect("not more cleanups than answers") })
    }
}

fn done() -> Option<Result<CleanupReport, ObjectError>> {
    Some(Ok(CleanupReport::default()))
}

fn jobs(store: &Arc<FakeStore>, cleanup: &Arc<FakeCleanup>) -> Arc<Jobs> {
    Arc::new(Jobs {
        store: Arc::clone(store) as Arc<dyn JobStore>,
        cleanup: Arc::clone(cleanup) as Arc<dyn ObjectCleanup>,
        sessions: Arc::new(FakeSessions(Mutex::new(
            [Ok(4), Err(StoreError::Unavailable)].into(),
        ))),
        events: Arc::default(),
        console: Console::new(LogFormat::Text),
        pace: Pace {
            check: Duration::from_millis(20),
            retry: Duration::from_millis(1),
            longest_retry: Duration::from_millis(4),
        },
        wake: watch::Sender::new(()),
        stopped: AtomicBool::new(false),
    })
}

/// Runs the jobs until the condition holds.
fn run_until(jobs: &Arc<Jobs>, condition: impl Fn() -> bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        jobs.start();
        tokio::time::timeout(Duration::from_secs(20), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the jobs get there");
    });
}

fn listing(names: &[&str], count: u64) -> Listing {
    Listing {
        count,
        first: names.iter().map(|name| (*name).to_owned()).collect(),
    }
}

#[test]
fn a_job_whose_hand_over_got_lost_still_runs() {
    let store = FakeStore::with(Script {
        waiting: 2,
        claim_failures: [StoreError::Unavailable, StoreError::OutcomeUnknown].into(),
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([done(), done()]);
    run_until(&jobs(&store, &cleanup), || store.script().ended.len() == 2);
    assert_eq!(cleanup.runs(), 2);
    assert!(store.script().ended.iter().all(|(_, end)| end.is_ok()));
}

#[test]
fn an_end_that_could_not_be_recorded_is_recorded_again_without_another_run() {
    let store = FakeStore::with(Script {
        waiting: 1,
        finish_failures: [
            StoreError::Unavailable,
            StoreError::OutcomeUnknown,
            StoreError::Conflict,
        ]
        .into(),
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([done()]);
    run_until(&jobs(&store, &cleanup), || !store.script().ended.is_empty());
    assert_eq!(cleanup.runs(), 1);
    let ended = store.script().ended.clone();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].1, Ok(()));
    assert_eq!(ended[0].0.len(), 1);
}

#[test]
fn content_that_the_database_refuses_does_not_keep_the_job_open() {
    let store = FakeStore::with(Script {
        waiting: 1,
        finish_failures: [StoreError::InvalidValue].into(),
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([done()]);
    run_until(&jobs(&store, &cleanup), || !store.script().ended.is_empty());
    let (lines, result) = store.script().ended.remove(0);
    assert_eq!(result.unwrap_err().code, "not_recorded");
    assert!(lines.is_empty());
}

#[test]
fn a_panic_ends_only_its_job() {
    let store = FakeStore::with(Script {
        waiting: 2,
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([None, done()]);
    run_until(&jobs(&store, &cleanup), || store.script().ended.len() == 2);
    let ended = store.script().ended.clone();
    assert_eq!(ended[0].1.clone().unwrap_err().code, "internal_error");
    assert_eq!(ended[1].1, Ok(()));
}

#[test]
fn the_schedule_adds_due_jobs_and_wakes_the_workers() {
    let store = FakeStore::with(Script {
        due: true,
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([done(), done()]);
    let checks = Cell::new(None);
    run_until(&jobs(&store, &cleanup), || {
        let mut script = store.script();
        if script.ended.len() == 1 && checks.get().is_none() {
            // The second job appears without a signal.
            script.waiting = 1;
            checks.set(Some(script.schedule_checks));
        }
        script.ended.len() == 2
    });
    assert!(checks.get() < Some(store.script().schedule_checks));
}

#[test]
fn open_pages_learn_of_every_change_once_it_is_committed() {
    let store = FakeStore::with(Script {
        due: true,
        claim_failures: [StoreError::OutcomeUnknown].into(),
        finish_failures: [StoreError::OutcomeUnknown].into(),
        ..Script::default()
    });
    let jobs = jobs(&store, &FakeCleanup::answering([done()]));
    let mut hints = jobs.events.subscribe().unwrap();
    run_until(&jobs, || store.script().ended.len() == 1);
    let hints: Vec<_> = std::iter::from_fn(|| hints.try_recv().ok()).collect();
    // Added, begun and ended.
    assert_eq!(hints, [Hint::Job(id(), JobKind::CleanUpObjects); 3]);
}

#[test]
fn a_job_that_a_person_starts_runs_at_once_also_without_an_answer_of_the_database() {
    let store = FakeStore::with(Script {
        enqueue_failures: [StoreError::OutcomeUnknown].into(),
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([done(), done()]);
    let mut jobs = jobs(&store, &cleanup);
    // The schedule does not wake anybody in this test.
    Arc::get_mut(&mut jobs).unwrap().pace.check = Duration::from_secs(3600);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        jobs.start();
        for (ended, answer) in [(1, Err(StoreError::OutcomeUnknown)), (2, Ok(id()))] {
            // The workers wait before anything is there.
            tokio::time::sleep(Duration::from_millis(5)).await;
            assert_eq!(JobControl::start(jobs.as_ref(), RESPECT).await, answer);
            tokio::time::timeout(Duration::from_secs(20), async {
                while store.script().ended.len() < ended {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the job runs");
        }
    });
}

#[test]
fn nothing_begins_after_the_stop_and_nobody_waits_for_a_job() {
    let store = FakeStore::with(Script {
        waiting: 2,
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([]);
    let first = jobs(&store, &cleanup);
    // The runtime ends while the first job still runs.
    run_until(&first, || cleanup.runs() == 1);
    assert!(store.script().running && store.script().ended.is_empty());

    let cleanup = FakeCleanup::answering([done(), done()]);
    let stopped = jobs(&store, &cleanup);
    stopped.stop();
    let begin = Instant::now();
    run_until(&stopped, || begin.elapsed() > Duration::from_millis(40));
    assert_eq!((cleanup.runs(), store.script().attempts), (0, 1));

    // The next start takes the job up again.
    run_until(&jobs(&store, &cleanup), || store.script().ended.len() == 2);
}

#[test]
fn a_cleanup_reports_what_needs_a_person() {
    let report = CleanupReport {
        trashed: 3,
        removed: 2,
        unknown: listing(&["stray"], 1),
        ..CleanupReport::default()
    };
    let held_back = CleanupReport {
        held_back: Some(70),
        ..CleanupReport::default()
    };
    let lost = CleanupReport {
        lost: listing(&["first", "second"], 5),
        ..held_back.clone()
    };
    let answers = [
        Ok(report),
        Ok(held_back),
        Ok(lost),
        Err(ObjectError::Storage),
    ];
    let store = FakeStore::with(Script {
        waiting: answers.len(),
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering(answers.map(Some));
    run_until(&jobs(&store, &cleanup), || store.script().ended.len() == 4);

    let ended = store.script().ended.clone();
    let codes: Vec<_> = ended
        .iter()
        .map(|(_, result)| result.as_ref().map_err(|failure| failure.code))
        .collect();
    assert_eq!(
        codes,
        [
            Ok(&()),
            Err("cleanup_held_back"),
            Err("objects_missing"),
            Err("cleanup_failed")
        ]
    );
    let text = |index: usize| -> Vec<&str> {
        let lines: &Vec<JobLogLine> = &ended[index].0;
        lines.iter().map(|line| line.message.as_str()).collect()
    };
    assert_eq!(
        text(0),
        [
            "Unused objects moved to the trash: 3. Removed from the trash for good: 2.",
            "Files that belong to no object, which stay where they are: stray"
        ]
    );
    // The more serious finding is the failure, and the log has both.
    assert!(text(2)[1].starts_with("70 objects are unused"));
    assert_eq!(
        text(2)[2],
        "Objects without their file: first, second and 3 more"
    );
    assert!(text(3).is_empty());
}

#[test]
fn ended_sessions_are_removed_by_a_job_of_its_own() {
    let store = FakeStore::with(Script {
        kind: Some(JobKind::CleanUpSessions),
        waiting: 2,
        ..Script::default()
    });
    let cleanup = FakeCleanup::answering([]);
    run_until(&jobs(&store, &cleanup), || store.script().ended.len() == 2);
    let ended = store.script().ended.clone();
    assert_eq!(ended[0].1, Ok(()));
    assert_eq!(ended[0].0[0].message, "Ended sessions removed: 4.");
    assert_eq!(ended[1].1.clone().unwrap_err().code, "cleanup_failed");
}

#[test]
fn a_log_has_limits() {
    let log = JobLog {
        kind: JobKind::CleanUpObjects,
        console: Console::new(LogFormat::Text),
        lines: Arc::default(),
    };
    log.add(JobLogLevel::Info, &"ä".repeat(MAX_LINE_BYTES));
    for _ in 0..MAX_LINES + 5 {
        log.add(JobLogLevel::Info, "line");
    }
    let lines = log.lines();
    assert_eq!(lines[0].message.len(), MAX_LINE_BYTES);
    assert_eq!(lines.len(), MAX_LINES + 1);
    assert_eq!(lines[MAX_LINES - 1].message, "line");
    assert_eq!(lines[MAX_LINES].level, JobLogLevel::Warn);
}
