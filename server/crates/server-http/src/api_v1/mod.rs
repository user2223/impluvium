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
//! Signing in with a password, signing out, the setup of the first administrator, the server
//! information and the signed-in account have handlers. The other routes carry their contracts
//! (who may call, which body, which answer) but no behaviour yet: they answer with the API error
//! for a missing implementation and change nothing. The policies and the request and response
//! shapes are the intended rules. The routes of the signed-in account, of tokens and of the account administration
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
pub mod events;
mod news;
mod notifications;
mod object;
mod pairing;
mod screenshot;
mod server;
pub(crate) mod sockets;
mod store;
mod token;
mod user;

use std::time::Duration;

use server_api_types::{ErrorCode, FieldError};
use server_domain::policy::{Policy, Requirement, Right, SessionKind};
use server_domain::ports::accounts::AccountField;

use crate::error::HttpError;
use crate::registry::{Limits, Route, Services};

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
/// System tokens receive only their mapped scoped rights. Never grant an implicit admin:manage
/// to system tokens or grant it to personal tokens: older administration routes still accept
/// that broad right.
fn admin_system(right: &'static str) -> Policy {
    let named = Right::new(right).expect("the right is valid");
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Administration)
            .require_rights(&[named])
            .expect("the list of rights is not empty"),
    )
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

/// Names the fields of a new account that do not follow the rules.
fn invalid_fields(fields: Vec<AccountField>) -> HttpError {
    let error = |field| {
        let (name, code) = match field {
            AccountField::Username => ("username", "too_short"),
            AccountField::Email => ("email", "invalid"),
            AccountField::DisplayName => ("displayName", "invalid"),
            AccountField::Password => ("password", "too_short"),
        };
        FieldError::new(name, code)
    };
    HttpError::with_fields(
        ErrorCode::InvalidRequestBody,
        fields.into_iter().map(error).collect(),
    )
}

/// All routes of this module.
///
/// # Panics
///
/// Never in practice: paths, policies and contracts are fixed and valid, which the tests of this
/// module check.
pub fn routes(services: &Services) -> Vec<Route> {
    let Services {
        accounts,
        invitations,
        jobs,
        events,
        instance,
        objects,
    } = services;
    server::routes(accounts, instance)
        .into_iter()
        .chain(auth::routes(accounts, invitations))
        .chain(pairing::routes())
        .chain(admin_auth::routes(invitations))
        .chain(user::routes(accounts))
        .chain(token::routes())
        .chain(admin_users::routes(accounts, invitations))
        .chain(admin_game::routes())
        .chain(admin_company::routes())
        .chain(admin_tags::routes())
        .chain(admin_library::routes())
        .chain(admin_depot::routes())
        .chain(admin_groups::routes())
        .chain(admin_import::routes())
        .chain(admin_settings::routes(instance))
        .chain(admin_system::routes())
        .chain(admin_tasks::routes(jobs))
        .chain(events::routes(events))
        .chain(admin_news::routes())
        .chain(store::routes())
        .chain(catalog::routes())
        .chain(collection::routes())
        .chain(object::routes(objects, instance))
        .chain(screenshot::routes())
        .chain(news::routes())
        .chain(notifications::routes())
        .collect()
}

#[cfg(test)]
mod tests;
