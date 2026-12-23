// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The stream of hints: who learns what, and when it ends.

use std::time::{Duration, Instant};

use axum::body::BodyDataStream;
use axum::response::Response;
use futures_util::StreamExt;
use server_domain::ports::jobs::JobKind;
use server_domain::record_id::JobId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

use super::*;
use crate::api_v1::events::{Events, Hint};
use crate::router::ApplicationRouter;
use crate::serve::{BoundListener, serve};

const EVENTS: &str = "/api/v1/events";
const JOB: &str = "60000000-0000-0000-0000-000000000001";

fn hint() -> Hint {
    Hint::Job(JobId::parse(JOB).unwrap(), JobKind::CleanUpObjects)
}

fn app(events: &Arc<Events>) -> ApplicationRouter {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    let registry = built_with(&Services {
        events: Arc::clone(events),
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default())
}

async fn connect(router: &Router, session: &str) -> Response {
    let (name, value) = cookie(session);
    let request = Request::builder()
        .uri(EVENTS)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header(name, value)
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

/// Everything that comes until the stream ends.
async fn rest(stream: BodyDataStream) -> String {
    let parts: Vec<_> = stream.map(|part| part.unwrap().to_vec()).collect().await;
    String::from_utf8(parts.concat()).unwrap()
}

/// The clock stands still, and jumps to the next deadline when everything waits.
fn block_on(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(test);
}

#[test]
fn only_a_finished_browser_session_may_listen() {
    let events = Arc::new(Events::default());
    let router = app(&events).into_router();
    // A stream that begins would not end by itself.
    events.close();
    assert_matrix(
        &router,
        &[("GET", EVENTS)],
        &[
            ("user", Some("user"), true, 503),
            ("admin", Some("admin"), true, 503),
            ("pending", Some("pending"), true, 403),
            ("store window", Some("store"), true, 403),
            ("admin token", Some("tok-admin"), false, 403),
            ("anonymous", None, true, 401),
        ],
    );
}

#[test]
fn a_hint_names_the_job_and_reaches_only_who_may_see_it() {
    block_on(async {
        let events = Arc::new(Events::default());
        let router = app(&events).into_router();
        let admin = connect(&router, "admin").await;
        let user = connect(&router, "user").await;
        for response in [&admin, &user] {
            assert_eq!(response.status(), StatusCode::OK);
            for (name, value) in [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-cache"),
                ("x-accel-buffering", "no"),
                ("x-content-type-options", "nosniff"),
            ] {
                assert_eq!(response.headers()[name], value, "{name}");
            }
        }
        let mut admin = admin.into_body().into_data_stream();
        events.send(hint());
        let first = admin.next().await.unwrap().unwrap();
        assert_eq!(first, format!("event: task\ndata: {JOB}\n\n"));

        events.close();
        assert_eq!(rest(admin).await, "");
        assert_eq!(rest(user.into_body().into_data_stream()).await, "");
    });
}

#[test]
fn a_page_that_does_not_keep_up_has_to_connect_again() {
    block_on(async {
        let events = Arc::new(Events::default());
        let router = app(&events).into_router();
        let slow = connect(&router, "admin").await;
        for _ in 0..65 {
            events.send(hint());
        }
        assert_eq!(rest(slow.into_body().into_data_stream()).await, "");
        assert_eq!(connect(&router, "admin").await.status(), StatusCode::OK);
    });
}

#[test]
fn a_quiet_stream_has_a_comment_every_25_seconds_and_ends_after_ten_minutes() {
    block_on(async {
        let events = Arc::new(Events::default());
        let router = app(&events).into_router();
        let begin = tokio::time::Instant::now();
        let mut stream = connect(&router, "user")
            .await
            .into_body()
            .into_data_stream();
        assert_eq!(stream.next().await.unwrap().unwrap(), ":\n\n");
        assert_eq!(begin.elapsed().as_secs(), 25);
        let rest = rest(stream).await;
        assert!((22..=23).contains(&rest.matches(":\n\n").count()), "{rest}");
        assert_eq!(begin.elapsed().as_secs(), 600);
    });
}

#[test]
fn an_open_stream_does_not_delay_the_stop() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let events = Arc::new(Events::default());
        let listener = BoundListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let closing = Arc::clone(&events);
        let server = tokio::spawn(serve(listener, app(&events), async move {
            let _ = stopped.await;
            closing.close();
        }));

        let mut page = TcpStream::connect(address).await.unwrap();
        let (name, value) = cookie("admin");
        let request =
            format!("GET {EVENTS} HTTP/1.1\r\nHost: localhost\r\n{name}: {value}\r\n\r\n");
        page.write_all(request.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(page.read_u8().await.unwrap());
        }
        assert!(head.starts_with(b"HTTP/1.1 200"));

        events.send(hint());
        let mut chunk = [0; 128];
        let read = page.read(&mut chunk).await.unwrap();
        assert!(String::from_utf8_lossy(&chunk[..read]).contains(JOB));

        let begin = Instant::now();
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        assert!(begin.elapsed() < Duration::from_secs(2));
        // The page sees a proper end.
        let mut end = Vec::new();
        page.read_to_end(&mut end).await.unwrap();
        assert_eq!(end, b"0\r\n\r\n");
    });
}
