// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The server routes under `/auth`.
//!
//! `GET /auth/callback/oidc` is the address that identity providers were
//! configured with before the API moved; it forwards the browser to the
//! callback of the API and keeps the query exactly as it arrived.
//! `GET /auth/oidc` and `GET /auth/signout` are registered so that they never
//! fall through to the page shell, but they have no behaviour yet: they answer
//! with the API error for a missing implementation and change no state.

use std::time::Duration;

use axum::http::HeaderValue;
use server_api_types::ErrorCode;
use server_domain::policy::Policy;

use crate::error::HttpError;
use crate::registry::typed::{
    Context, NoCookies, NoHeaders, Nothing, RawQueryInput, TemporaryRedirect, UnspecifiedJson,
    bind, placeholder,
};
use crate::registry::{Csrf, Limits, Method, Route};

/// Where the old callback address leads.
const CALLBACK_TARGET: &str = "/api/v1/auth/oidc/callback";

fn limits() -> Limits {
    Limits::new(0, Duration::from_secs(5))
}

/// The redirect of the old callback address. The query is copied byte for
/// byte; an empty query is dropped.
fn callback_redirect(query: Option<&str>) -> Result<TemporaryRedirect, HttpError> {
    let mut location = String::from(CALLBACK_TARGET);
    if let Some(query) = query.filter(|query| !query.is_empty()) {
        location.push('?');
        location.push_str(query);
    }
    // The request target parser already refused control characters, space and quotes; a header
    // value additionally refuses DEL. Anything that still fails here is answered with 400.
    let Ok(location) = HeaderValue::from_str(&location) else {
        return Err(HttpError::new(ErrorCode::BadRequest));
    };
    Ok(TemporaryRedirect(location))
}

crate::endpoint! {
    Callback {
        state: (),
        params: Nothing,
        query: RawQueryInput,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: TemporaryRedirect,
        method: Method::Get,
        path: "/auth/callback/oidc",
        policy: public("the old callback address of identity providers; it only redirects"),
        limits: limits(),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    SignIn {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: UnspecifiedJson,
        method: Method::Get,
        path: "/auth/oidc",
        policy: public("the start of the single sign-on flow; not implemented yet"),
        limits: limits(),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    SignOut {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: UnspecifiedJson,
        method: Method::Get,
        path: "/auth/signout",
        policy: public("sign-out entry; not implemented yet and changes nothing"),
        limits: limits(),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

/// The three routes under `/auth`.
///
/// # Panics
///
/// Never in practice: paths, reasons and contracts are fixed and valid, which
/// the tests of this module check.
pub fn routes() -> Vec<Route> {
    let callback = bind::<Callback>(
        (),
        |_context: Context<Callback>, (), query: Option<String>, ()| async move {
            callback_redirect(query.as_deref())
        },
    )
    .expect("the callback route is valid");
    let sign_in = placeholder::<SignIn>().expect("the sign-in route is valid");
    let sign_out = placeholder::<SignOut>().expect("the sign-out route is valid");
    vec![callback, sign_in, sign_out]
}

fn public(reason: &'static str) -> Policy {
    Policy::public(reason).expect("the reason is not empty")
}

#[cfg(test)]
mod tests;
