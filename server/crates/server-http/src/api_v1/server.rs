// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `GET /api/v1`, `GET /api/v1/settings` and `POST /api/v1/setup`.

use server_api_types::contracts::server::{ServerInfo, ServerSettings};
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use super::{account_right, limits, public};
use crate::registry::typed::{JsonReply, NoContent, NoCookies, NoHeaders, Nothing, placeholder};
use crate::registry::{Csrf, Method, Route};

const SETTINGS_RIGHT: &str = "settings:read";

/// The right of the one-time setup token. No role carries it.
pub(super) const SETUP_RIGHT: &str = "setup:run";

crate::endpoint! {
    GetServer {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ServerInfo>,
        method: Method::Get,
        path: "/api/v1",
        policy: public("the name and version of the server, for sign-in pages and clients that look for a server"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetSettings {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ServerSettings>,
        method: Method::Get,
        path: "/api/v1/settings",
        policy: account_right(SETTINGS_RIGHT),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostSetup {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/setup",
        policy: Policy::protected(
            Requirement::authenticated()
                .require_rights(&[Right::new(SETUP_RIGHT).expect("the right name is valid")])
                .expect("the list of rights is not empty")
                .require_session(SessionKind::Token),
        ),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    let info = placeholder::<GetServer>().expect("the server information route is valid");
    // Needs the right `settings:read`: users, administrators and the store window of the desktop
    // client hold it; a token needs it explicitly.
    let settings = placeholder::<GetSettings>().expect("the settings route is valid");
    // Only the one-time setup token may finish the setup; it is deleted afterwards. No body, and
    // an empty 204 answer. How the first-run setup reaches this route is still open and is
    // decided together with the setup credential; this is today's rule, not the final one.
    let setup = placeholder::<PostSetup>().expect("the setup route is valid");
    vec![info, settings, setup]
}
