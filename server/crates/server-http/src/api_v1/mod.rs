// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The routes of the server information, the settings, the first-run setup, sign-in and the
//! administration of sign-in methods, the signed-in account, tokens and the administration of
//! accounts, catalog and library administration, the public catalog, collections, objects,
//! screenshots, news and notifications.
//!
//! When the credential resolver lands, client-mode web tokens issued by
//! `server/server/api/v1/client/user/webtoken.post.ts` for the desktop store window must resolve
//! as a store session or device, never as a service token. Otherwise account_right routes
//! would lock the store window out of its settings, profile, catalog and collection controls.
//!
//! These routes carry their contracts (who may call, which body, which answer) but no behaviour
//! yet: every handler answers with the API error for a missing implementation and changes
//! nothing. The policies and the request and response shapes are the intended rules, except that
//! how the first-run setup reaches `POST /api/v1/setup`, `GET /api/v1/admin/auth` and
//! `POST /api/v1/admin/auth/invitation` is still open and is decided together with the setup
//! credential. The routes of the signed-in account, of tokens and of the account administration
//! follow the rules their handlers have today; where a rule cannot be written as a policy yet,
//! the module of the route says so.

mod admin_auth;
mod admin_company;
mod admin_depot;
mod admin_game;
mod admin_groups;
mod admin_import;
mod admin_library;
mod admin_news;
mod admin_settings;
mod admin_system;
mod admin_tags;
mod admin_tasks;
mod admin_users;
mod auth;
mod catalog;
pub mod classified;
mod collection;
mod news;
mod notifications;
mod object;
mod screenshot;
mod server;
mod store;
mod token;
mod user;

use std::time::Duration;

use axum::response::{IntoResponse, Response};
use server_api_types::ErrorCode;
use server_domain::policy::{Policy, Requirement, Right, SessionKind};

use crate::error::HttpError;
use crate::registry::{Limits, Route};

/// Default JSON body limit, in bytes.
const JSON_BODY_LIMIT: u64 = 64 * 1024;

/// Larger JSON bodies: full game descriptions, mass imports and complete member lists.
const LARGE_JSON_BODY_LIMIT: u64 = 1024 * 1024;

/// Largest raw upload or admin multipart image form, including framing, in bytes.
const UPLOAD_BODY_LIMIT: u64 = 32 * 1024 * 1024;

/// Checks the named right for an account session, personal token or device. Service tokens
/// have no account and cannot satisfy this policy, even when they hold the right.
fn account_right(name: &'static str) -> Policy {
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Account)
            .require_rights(&[Right::new(name).expect("the right is valid")])
            .expect("the list of rights is not empty"),
    )
}

/// Nitro system ACLs require an admin browser session or a system token with a named ACL.
/// The session's account must have Role::Admin in addition to the required scoped rights,
/// even when a named right is also carried by ordinary users.
/// System tokens receive only their mapped scoped rights, with legacy setup mapped to
/// setup:run. Never grant an implicit admin:manage to system tokens or grant it to personal
/// tokens: older administration routes still accept that broad right.
fn admin_system(right: &'static str, setup: bool) -> Policy {
    let named = Right::new(right).expect("the right is valid");
    let requirement = Requirement::authenticated().require_session(SessionKind::Administration);
    let requirement = if setup {
        requirement
            .require_any_rights(&[named, Right::new("setup:run").expect("the right is valid")])
    } else {
        requirement.require_rights(&[named])
    };
    Policy::protected(requirement.expect("the list of rights is not empty"))
}

fn limits(max_body_bytes: u64) -> Limits {
    Limits::new(max_body_bytes, Duration::from_secs(10))
}

fn public(reason: &'static str) -> Policy {
    Policy::public(reason).expect("the reason is not empty")
}

/// A signed-in browser session with a finished sign-in. Tokens, the store window and a session
/// that still owes its second factor do not pass; no right is named because no right can say
/// "a browser session".
fn session_only() -> Policy {
    Policy::protected(Requirement::authenticated().require_session(SessionKind::Interactive))
}

async fn not_implemented() -> Response {
    HttpError::new(ErrorCode::NotImplemented).into_response()
}

/// All routes of this module.
///
/// # Panics
///
/// Never in practice: paths, policies and contracts are fixed and valid, which the tests of this
/// module check.
pub fn routes() -> Vec<Route> {
    server::routes()
        .into_iter()
        .chain(auth::routes())
        .chain(admin_auth::routes())
        .chain(user::routes())
        .chain(token::routes())
        .chain(admin_users::routes())
        .chain(admin_game::routes())
        .chain(admin_company::routes())
        .chain(admin_tags::routes())
        .chain(admin_library::routes())
        .chain(admin_depot::routes())
        .chain(admin_groups::routes())
        .chain(admin_import::routes())
        .chain(admin_settings::routes())
        .chain(admin_system::routes())
        .chain(admin_tasks::routes())
        .chain(admin_news::routes())
        .chain(store::routes())
        .chain(catalog::routes())
        .chain(collection::routes())
        .chain(object::routes())
        .chain(screenshot::routes())
        .chain(news::routes())
        .chain(notifications::routes())
        .collect()
}

#[cfg(test)]
mod tests;
