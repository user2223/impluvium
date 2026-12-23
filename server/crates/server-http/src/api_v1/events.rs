// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1/events`: tells an open page that something has changed.
//!
//! A hint names what changed and nothing more. The page then loads it on the usual way, which
//! checks the rights. So nothing is kept for a page that was not connected: it loads what it
//! shows after every connection, and that is also what a page does that was too slow to follow.
//!
//! What a session may learn is decided when it connects. After ten minutes the stream ends and
//! the page connects again.

use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream;
use server_api_types::ErrorCode;
use server_domain::ports::jobs::JobKind;
use server_domain::record_id::JobId;
use tokio::sync::broadcast;
use tokio::time::Instant;

use super::{admin_tasks, limits, session_only};
use crate::error::HttpError;
use crate::registry::typed::{Context, EventReply, NoCookies, NoHeaders, Nothing, bind};
use crate::registry::{Csrf, Method, Route};

/// How many hints may wait for a page.
const WAITING: usize = 64;
/// How long one stream lasts.
const LIFETIME: Duration = Duration::from_secs(600);
/// Keeps the connection open where a proxy ends quiet ones, often after a minute.
const COMMENT_EVERY: Duration = Duration::from_secs(25);

/// What has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// A job was added, began or ended.
    Job(JobId, JobKind),
}

/// Passes hints on to the pages that are connected.
pub struct Events(Mutex<Option<broadcast::Sender<Hint>>>);

impl Default for Events {
    fn default() -> Self {
        Self(Mutex::new(Some(broadcast::Sender::new(WAITING))))
    }
}

impl Events {
    /// Tells every page that may know. Call this after the change is committed.
    pub fn send(&self, hint: Hint) {
        if let Some(sender) = &*self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            // Without a listener nobody needs to know.
            let _ = sender.send(hint);
        }
    }

    /// Ends every stream and allows no other. Otherwise the stop would wait for them.
    pub fn close(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The hints from now on. Nothing once the server stops.
    pub fn subscribe(&self) -> Option<broadcast::Receiver<Hint>> {
        let sender = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sender.as_ref().map(broadcast::Sender::subscribe)
    }
}

/// One connected page.
struct Reader {
    hints: broadcast::Receiver<Hint>,
    /// The kinds of jobs it may know about.
    jobs: Vec<JobKind>,
    ends: Instant,
}

impl Reader {
    /// Nothing means that the stream ends: its time is over, the server stops, or the page did not
    /// keep up.
    async fn next(&mut self) -> Option<Event> {
        loop {
            let next = tokio::time::timeout_at(self.ends, self.hints.recv()).await;
            match next.ok()?.ok()? {
                Hint::Job(id, kind) if self.jobs.contains(&kind) => {
                    return Some(Event::default().event("task").data(id.to_string()));
                }
                Hint::Job(..) => {}
            }
        }
    }
}

type State = Arc<Events>;

crate::endpoint! {
    GetEvents {
        state: State,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: EventReply,
        method: Method::Get,
        path: "/api/v1/events",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

async fn events(
    context: Context<GetEvents>,
    (): (),
    (): (),
    (): (),
) -> Result<EventReply, HttpError> {
    let hints = context.state.subscribe();
    let reader = Reader {
        hints: hints.ok_or_else(|| HttpError::new(ErrorCode::NotReady))?,
        jobs: admin_tasks::visible_kinds(context.principal.principal()),
        ends: Instant::now() + LIFETIME,
    };
    let events = stream::unfold(reader, |mut reader| async move {
        let event = reader.next().await?;
        Some((Ok::<_, Infallible>(event), reader))
    });
    let comments = KeepAlive::new().interval(COMMENT_EVERY);
    Ok(EventReply::new(Sse::new(events).keep_alive(comments)))
}

pub(super) fn routes(state: &State) -> Vec<Route> {
    vec![bind::<GetEvents>(Arc::clone(state), events).expect("the route is valid")]
}
