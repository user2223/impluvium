// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    io,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use impluvium_engine::{
    Error, Result,
    events::{Event, Notice, Outcome, Progress},
    operation::{BlockingPool, CancellationToken, checkpoint},
    state::Counter,
};
use impluvium_platform::error::{Error as PlatformError, ErrorKind};
use tokio::{
    runtime::Handle,
    sync::Notify,
    time::{sleep, timeout},
};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(5);

fn phase() -> Notice {
    Notice::Phase {
        phase: String::from("writing"),
    }
}

fn progress(bytes: u64) -> Progress {
    Progress {
        phase: String::from("writing"),
        network_bytes: Counter(0),
        written_bytes: Counter(bytes),
        verified_bytes: Counter(0),
        network_total: None,
        write_total: Some(Counter(u64::MAX)),
        verify_total: None,
        files_done: Counter(0),
        files_total: Some(Counter(0)),
        bytes_per_second: None,
    }
}

fn pool(queued: usize) -> Result<BlockingPool> {
    BlockingPool::new(Handle::current(), NonZeroUsize::MIN, queued)
}

#[tokio::test(flavor = "current_thread")]
async fn full_event_channel_allows_cancellation_and_one_terminal_result() -> TestResult {
    let full = Arc::new(Notify::new());
    let signal = Arc::clone(&full);
    let cancel = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        context.mark_resumable();
        context.notice(phase()).await?;
        signal.notify_one();
        context.notice(phase()).await?;
        Ok(Outcome::success())
    })?;
    let mut drained = operation.progress();
    timeout(WAIT, full.notified()).await?;
    operation.cancel();
    assert_eq!(timeout(WAIT, drained.changed()).await?, None);
    assert_eq!(
        timeout(WAIT, operation.next_event()).await?,
        Some(Event::Notice(phase()))
    );
    let terminal = timeout(WAIT, operation.next_event()).await?;
    let Some(Event::Result(terminal)) = terminal else {
        return Err(io::Error::other("missing terminal result").into());
    };
    assert_eq!(terminal.code(), "cancelled");
    assert!(terminal.resumable());
    assert_eq!(timeout(WAIT, operation.next_event()).await?, None);
    assert_eq!(timeout(WAIT, operation.join()).await?, terminal);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn closed_event_channel_allows_join_and_cancel_before_file_enqueue() -> TestResult {
    let ready = Arc::new(Notify::new());
    let signal = Arc::clone(&ready);
    let release = Arc::new(Notify::new());
    let released = Arc::clone(&release);
    let started = Arc::new(AtomicBool::new(false));
    let ran = Arc::clone(&started);
    let parent = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &parent, move |context| async move {
        context.notice(phase()).await?;
        signal.notify_one();
        released.notified().await;
        context
            .blocking(move |_| {
                ran.store(true, Ordering::Release);
                Ok(())
            })
            .await?;
        Ok(Outcome::success())
    })?;
    timeout(WAIT, ready.notified()).await?;
    operation.close_events();
    parent.cancel();
    release.notify_one();
    assert_eq!(timeout(WAIT, operation.join()).await?.code(), "cancelled");
    assert!(!started.load(Ordering::Acquire));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_file_work_leaves_timer_and_progress_live() -> TestResult {
    let started = Arc::new(Notify::new());
    let signal = Arc::clone(&started);
    let finished = Arc::new(AtomicBool::new(false));
    let writer_finished = Arc::clone(&finished);
    let initial = Arc::new(Notify::new());
    let observed = Arc::clone(&initial);
    let (release, wait) = mpsc::channel();
    let cancel = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        context.progress(progress(0))?;
        context.progress(progress(1))?;
        let file = context.blocking(move |token| {
            signal.notify_one();
            let ready = wait.recv_timeout(WAIT).map_err(|_| Error::TaskFailed);
            writer_finished.store(true, Ordering::Release);
            ready?;
            checkpoint(token)
        });
        let reports = async {
            observed.notified().await;
            sleep(Duration::from_millis(250)).await;
            context.progress(progress(2))
        };
        let (file, reports) = tokio::join!(file, reports);
        reports?;
        file?;
        Ok(Outcome::success())
    })?;
    let mut latest = operation.progress();
    timeout(WAIT, started.notified()).await?;
    assert_eq!(timeout(WAIT, latest.changed()).await?, Some(progress(0)));
    initial.notify_one();
    assert_eq!(timeout(WAIT, latest.changed()).await?, Some(progress(2)));
    assert!(!finished.load(Ordering::Acquire));
    operation.cancel();
    release.send(())?;
    let terminal = timeout(WAIT, operation.next_event()).await?;
    assert!(finished.load(Ordering::Acquire));
    assert_eq!(timeout(WAIT, operation.join()).await?.code(), "cancelled");
    assert!(matches!(terminal, Some(Event::Result(_))));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn slow_consumer_holds_owned_progress_across_throttled_updates() -> TestResult {
    let first_observed = Arc::new(Notify::new());
    let observed = Arc::clone(&first_observed);
    let cancel = CancellationToken::new();
    let operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        context.progress(progress(0))?;
        context.progress(progress(1))?;
        observed.notified().await;
        sleep(Duration::from_millis(250)).await;
        context.progress(progress(2))?;
        Ok(Outcome::success())
    })?;
    let mut updates = operation.progress();
    let first: Progress = timeout(WAIT, updates.changed())
        .await?
        .ok_or_else(|| io::Error::other("missing initial progress"))?;
    let before = Instant::now();
    first_observed.notify_one();
    // Keep the first snapshot while the operation publishes another.
    assert_eq!(timeout(WAIT, updates.changed()).await?, Some(progress(2)));
    assert!(before.elapsed() >= Duration::from_millis(250));
    assert_eq!(first, progress(0));
    assert_eq!(updates.latest(), Some(progress(2)));
    assert_eq!(timeout(WAIT, updates.changed()).await?, None);
    assert!(timeout(WAIT, operation.join()).await?.is_ok());
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn progress_closes_after_join_with_a_retained_context() -> TestResult {
    let retained = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&retained);
    let cancel = CancellationToken::new();
    let operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        context.progress(progress(1))?;
        *saved.lock().map_err(|_| Error::TaskFailed)? = Some(context);
        Ok(Outcome::success())
    })?;
    let mut consumed = operation.progress();
    let mut unread = operation.progress();
    assert_eq!(timeout(WAIT, consumed.changed()).await?, Some(progress(1)));
    assert!(timeout(WAIT, operation.join()).await?.is_ok());

    assert_eq!(timeout(WAIT, consumed.changed()).await?, None);
    assert_eq!(timeout(WAIT, unread.changed()).await?, Some(progress(1)));
    assert_eq!(timeout(WAIT, unread.changed()).await?, None);
    let saved = retained.lock().map_err(|_| Error::TaskFailed)?;
    let context = saved
        .as_ref()
        .ok_or_else(|| io::Error::other("missing retained context"))?;
    assert!(matches!(
        context.progress(progress(2)),
        Err(Error::Cancelled)
    ));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_queue_is_bounded_and_cancelled_jobs_do_not_start() -> TestResult {
    let starts = Arc::new(Notify::new());
    let active = Arc::clone(&starts);
    let ran = Arc::new(AtomicBool::new(false));
    let should_stay_queued = Arc::clone(&ran);
    let admitted = Arc::new(Notify::new());
    let queued = Arc::clone(&admitted);
    let (release, wait) = mpsc::channel();
    let cancel = CancellationToken::new();
    let operation = pool(1)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        let first = context.blocking(move |token| {
            active.notify_one();
            wait.recv_timeout(WAIT).map_err(|_| Error::TaskFailed)?;
            checkpoint(token)
        });
        let followers = async {
            starts.notified().await;
            let second = context.blocking(move |_| {
                should_stay_queued.store(true, Ordering::Release);
                Ok(())
            });
            let inspect = async {
                let result = context.blocking(|_| Ok(())).await;
                assert!(matches!(result, Err(Error::BlockingQueueFull)));
                queued.notify_one();
            };
            let (second, ()) = tokio::join!(biased; second, inspect);
            second
        };
        let (first, second) = tokio::join!(first, followers);
        assert!(matches!(second, Err(Error::Cancelled)));
        first?;
        Ok(Outcome::success())
    })?;
    timeout(WAIT, admitted.notified()).await?;
    operation.cancel();
    release.send(())?;
    assert_eq!(timeout(WAIT, operation.join()).await?.code(), "cancelled");
    assert!(!ran.load(Ordering::Acquire));
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_file_waiter_and_async_panic_are_joined_before_completion() -> TestResult {
    let started = Arc::new(Notify::new());
    let signal = Arc::clone(&started);
    let finished = Arc::new(AtomicBool::new(false));
    let writer_finished = Arc::clone(&finished);
    let (release, wait) = mpsc::channel();
    let cancel = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        tokio::select! {
            result = context.blocking(move |token| {
                signal.notify_one();
                wait.recv_timeout(WAIT).map_err(|_| Error::TaskFailed)?;
                writer_finished.store(true, Ordering::Release);
                checkpoint(token)
            }) => result?,
            () = sleep(Duration::from_millis(100)) => {
                std::panic::resume_unwind(Box::new("test operation panic"));
            }
        }
        Ok(Outcome::success())
    })?;
    timeout(WAIT, started.notified()).await?;
    assert!(
        timeout(Duration::from_millis(200), operation.next_event())
            .await
            .is_err()
    );
    assert!(!finished.load(Ordering::Acquire));
    release.send(())?;
    let Some(Event::Result(terminal)) = timeout(WAIT, operation.next_event()).await? else {
        return Err(io::Error::other("missing terminal result").into());
    };
    assert!(finished.load(Ordering::Acquire));
    assert_eq!(terminal.code(), "task_failed");
    assert_eq!(timeout(WAIT, operation.next_event()).await?, None);
    assert_eq!(timeout(WAIT, operation.join()).await?, terminal);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_panic_reports_one_failure() -> TestResult {
    let cancel = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, |context| async move {
        let _: Result<()> = context
            .blocking(|_| {
                std::panic::resume_unwind(Box::new("test file worker panic"));
            })
            .await;
        Ok(Outcome::success())
    })?;
    let Some(Event::Result(terminal)) = timeout(WAIT, operation.next_event()).await? else {
        return Err(io::Error::other("missing terminal result").into());
    };
    assert_eq!(terminal.code(), "task_failed");
    assert_eq!(timeout(WAIT, operation.next_event()).await?, None);
    assert_eq!(timeout(WAIT, operation.join()).await?, terminal);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_file_waiter_preserves_the_job_error() -> TestResult {
    let started = Arc::new(Notify::new());
    let started_job = Arc::clone(&started);
    let abandoned = Arc::new(Notify::new());
    let dropped_waiter = Arc::clone(&abandoned);
    let (release, wait) = mpsc::channel();
    let cancel = CancellationToken::new();
    let mut operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, move |context| async move {
        tokio::select! {
            result = context.blocking(move |_| {
                started_job.notify_one();
                wait.recv_timeout(WAIT).map_err(|_| Error::TaskFailed)?;
                Err::<(), _>(PlatformError::new(ErrorKind::DiskFull).into())
            }) => result?,
            () = started.notified() => {}
        }
        dropped_waiter.notify_one();
        Ok(Outcome::success())
    })?;
    timeout(WAIT, abandoned.notified()).await?;
    release.send(())?;
    let Some(Event::Result(terminal)) = timeout(WAIT, operation.next_event()).await? else {
        return Err(io::Error::other("missing terminal result").into());
    };
    assert_eq!(terminal.code(), "disk_full");
    assert_eq!(timeout(WAIT, operation.next_event()).await?, None);
    assert_eq!(timeout(WAIT, operation.join()).await?, terminal);
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn observed_file_job_error_can_be_retried() -> TestResult {
    let cancel = CancellationToken::new();
    let operation = pool(0)?.start(NonZeroUsize::MIN, &cancel, |context| async move {
        let failed = context
            .blocking(|_| Err::<(), _>(PlatformError::new(ErrorKind::Io).into()))
            .await;
        assert!(matches!(failed, Err(error) if error.code() == "io"));
        context.blocking(|_| Ok(())).await?;
        Ok(Outcome::success())
    })?;
    assert!(timeout(WAIT, operation.join()).await?.is_ok());
    Ok(())
}

#[test]
fn event_json_preserves_large_counters_and_cli_codes() -> TestResult {
    let line = progress(u64::MAX).json_line()?;
    assert!(line.ends_with('\n'));
    let event: serde_json::Value = serde_json::from_str(&line)?;
    assert_eq!(event.get("v").and_then(serde_json::Value::as_u64), Some(1));
    assert_eq!(
        event.get("type").and_then(serde_json::Value::as_str),
        Some("progress")
    );
    assert_eq!(
        event
            .get("written_bytes")
            .and_then(serde_json::Value::as_str),
        Some("18446744073709551615")
    );
    let line = Event::Result(Outcome::failure(&Error::ChangeDeferred, true)).json_line()?;
    let result: serde_json::Value = serde_json::from_str(&line)?;
    assert_eq!(
        result.get("code").and_then(serde_json::Value::as_str),
        Some("change_deferred")
    );
    assert_eq!(
        result.get("type").and_then(serde_json::Value::as_str),
        Some("result")
    );
    assert_eq!(Outcome::steam_pending().cli_exit_code(), 3);
    assert_eq!(Outcome::auth_required().cli_exit_code(), 4);
    assert_eq!(Outcome::failure(&Error::Cancelled, true).cli_exit_code(), 5);
    assert_eq!(Outcome::success().cli_exit_code(), 0);
    Ok(())
}
