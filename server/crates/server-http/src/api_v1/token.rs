// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The tokens of an account and of the server.
//!
//! The routes under `/api/v1/user/token` are for a signed-in browser session: a token cannot
//! create or remove tokens. The routes under `/api/v1/admin/token` need the right
//! `admin:manage` and a signed-in browser session too, so a token that holds `admin:manage`
//! cannot hand out or remove tokens. The answers that carry a token (`POST` on both prefixes) and
//! the answer about the caller (`GET /api/v1/token`) are marked `no_store`.
//!
//! `GET /api/v1/token` answers the rights of the credential that asks. It answers `null` to an
//! anonymous caller and to a session that still owes its second factor; a valid browser
//! session, the store window or a valid API token gets its own rights. A policy cannot say
//! "answer nothing" yet, so the route is public and its handler must resolve the credential
//! itself and apply these rules.
//!
//! Rules for the handlers that come later:
//!
//! - `DELETE /api/v1/user/token/{id}` stays within the tokens of the caller's account and
//!   `DELETE /api/v1/admin/token/{id}` within the tokens the administration lists. Both refuse
//!   an unknown id, and neither deletes a fallback element when the id matches nothing.
//! - The routes of the account's tokens need an account behind the caller; a service token has
//!   none and is rejected.
//! - A personal token may never be granted `admin:manage`, whatever the owner may do. Rights
//!   stored under old names (`read`, ...) need a mapping in the token resolver that replaces the
//!   test table.

use server_api_types::contracts::token::{
    AclDescriptions, ApiTokenList, GrantedAcls, NewApiToken, TokenCreate,
};
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use super::{JSON_BODY_LIMIT, limits, public, session_only};
use crate::registry::typed::{
    Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, PathInput, Uuid, placeholder,
};
use crate::registry::{Csrf, Method, Route};

/// The right `admin:manage` held by a signed-in browser session; a token that holds the right
/// does not pass.
fn admin_session() -> Policy {
    let right = Right::new("admin:manage").expect("the right name is valid");
    Policy::protected(
        Requirement::authenticated()
            .require_rights(&[right])
            .expect("the list of rights is not empty")
            .require_session(SessionKind::Interactive),
    )
}

crate::endpoint! {
    GetUserToken {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ApiTokenList>,
        method: Method::Get,
        path: "/api/v1/user/token",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostUserToken {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<TokenCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewApiToken>,
        method: Method::Post,
        path: "/api/v1/user/token",
        policy: session_only(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteUserTokenId {
        state: (),
        params: PathInput<Uuid, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/user/token/{id}",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetUserTokenAcls {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AclDescriptions>,
        method: Method::Get,
        path: "/api/v1/user/token/acls",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminToken {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ApiTokenList>,
        method: Method::Get,
        path: "/api/v1/admin/token",
        policy: admin_session(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminToken {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<TokenCreate>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NewApiToken>,
        method: Method::Post,
        path: "/api/v1/admin/token",
        policy: admin_session(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminTokenId {
        state: (),
        params: PathInput<Uuid, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/admin/token/{id}",
        policy: admin_session(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminTokenAcls {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AclDescriptions>,
        method: Method::Get,
        path: "/api/v1/admin/token/acls",
        policy: admin_session(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetToken {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<GrantedAcls>,
        method: Method::Get,
        path: "/api/v1/token",
        policy: public(
                "lists the rights of the credential of the caller, or null when there is none; the answer is only about the caller itself",
            ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetUserToken>().expect("the token route is valid"),
        placeholder::<PostUserToken>().expect("the token route is valid"),
        placeholder::<DeleteUserTokenId>().expect("the token route is valid"),
        placeholder::<GetUserTokenAcls>().expect("the token route is valid"),
        placeholder::<GetAdminToken>().expect("the token route is valid"),
        placeholder::<PostAdminToken>().expect("the token route is valid"),
        placeholder::<DeleteAdminTokenId>().expect("the token route is valid"),
        placeholder::<GetAdminTokenAcls>().expect("the token route is valid"),
        placeholder::<GetToken>().expect("the granted rights route is valid"),
    ]
}
