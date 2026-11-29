// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Browser-session contracts for claiming and approving a pending device.
//! Claiming binds the pending client to the caller. Approval must check that same ownership.
//! The claim uses the browser's existing GET path with a same-origin check.

use server_api_types::contracts::pairing::{
    PairingCallback, PairingClient, PairingClientId, PairingCodeQuery,
};
use server_domain::policy::{MfaLevel, Policy, Requirement, SessionKind};

use super::{JSON_BODY_LIMIT, limits};
use crate::registry::typed::{
    JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, QueryInput, TextReply,
    placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

fn pairing_session() -> Policy {
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Interactive)
            .require_mfa(MfaLevel::Completed),
    )
}

crate::endpoint! {
    ClaimClient {
        state: (),
        params: Nothing,
        query: QueryInput<PairingClientId>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<PairingClient>,
        method: Method::Get,
        path: "/api/v1/client/auth",
        policy: pairing_session(),
        limits: limits(0),
        csrf: Csrf::SameOriginGet,
        no_store: true,
        query_fields: [scalar("id", ParamType::String)],
    }
}

crate::endpoint! {
    ApproveCallback {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<PairingClientId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<PairingCallback>,
        method: Method::Post,
        path: "/api/v1/client/auth/callback",
        policy: pairing_session(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    ResolveCode {
        state: (),
        params: Nothing,
        query: QueryInput<PairingCodeQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: TextReply,
        method: Method::Get,
        path: "/api/v1/client/auth/code",
        policy: pairing_session(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("code", ParamType::String)],
    }
}

crate::endpoint! {
    ApproveCode {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<PairingClientId>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/client/auth/code",
        policy: pairing_session(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<ClaimClient>().expect("the route is valid"),
        placeholder::<ApproveCallback>().expect("the route is valid"),
        placeholder::<ResolveCode>().expect("the route is valid"),
        placeholder::<ApproveCode>().expect("the route is valid"),
    ]
}
