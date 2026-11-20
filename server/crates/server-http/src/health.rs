// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Liveness and readiness probes.
//!
//! `GET /api/health/live` says the process serves requests and is always
//! `200` while it does. `GET /api/health/ready` answers `200` only when the
//! injected [`ReadinessPort`] reports every dependency available, and `503`
//! with the web error shape otherwise. Both are public and appear in the
//! route inventory.

use std::sync::Arc;
use std::time::Duration;

use server_api_types::ErrorCode;
use server_domain::credential::BoxFuture;
use server_domain::policy::Policy;

use crate::error::HttpError;
use crate::registry::typed::{Context, NoCookies, NoHeaders, Nothing, ProbeReply, bind};
use crate::registry::{Csrf, Limits, Method, Route};

/// Reports whether every dependency of the server is available.
pub trait ReadinessPort: Send + Sync {
    /// `true` when the server can handle requests that need its dependencies.
    fn ready(&self) -> BoxFuture<'_, bool>;
}

/// The port of a server without dependencies: always ready.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDependencies;

impl ReadinessPort for NoDependencies {
    fn ready(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { true })
    }
}

crate::endpoint! {
    Live {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: ProbeReply,
        method: Method::Get,
        path: "/api/health/live",
        policy: public("liveness probe for supervisors and load balancers"),
        limits: Limits::new(0, Duration::from_secs(5)),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    Ready {
        state: Arc<dyn ReadinessPort>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: ProbeReply,
        method: Method::Get,
        path: "/api/health/ready",
        policy: public("readiness probe for supervisors and load balancers"),
        limits: Limits::new(0, Duration::from_secs(5)),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

/// The two probe routes.
///
/// # Panics
///
/// Never in practice: paths, reasons and contracts are fixed and valid, which
/// the tests of this module check.
pub fn routes(readiness: Arc<dyn ReadinessPort>) -> Vec<Route> {
    let live = bind::<Live>((), |_context: Context<Live>, (), (), ()| async {
        Ok(ProbeReply("{\"status\":\"live\"}"))
    })
    .expect("the liveness route is valid");
    let ready = bind::<Ready>(
        readiness,
        |context: Context<Ready>, (), (), ()| async move {
            if context.state.ready().await {
                Ok(ProbeReply("{\"status\":\"ready\"}"))
            } else {
                Err(HttpError::new(ErrorCode::NotReady))
            }
        },
    )
    .expect("the readiness route is valid");
    vec![live, ready]
}

fn public(reason: &'static str) -> Policy {
    Policy::public(reason).expect("the reason is not empty")
}
