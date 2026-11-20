// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Notifications require an account and the named user right; a service token has no account.
//! The desktop store web token has no notification rights. Its live transport is disabled in
//! client mode; a REST recovery attempt is refused by the same inherited ACL restriction.
//! Never grant it notification or administration rights implicitly.
//! All notification answers are caller-specific and no-store, including empty mutation answers.
//!
//! Later handlers must scope list, clear and readall to the caller's userId AND an intersection
//! between stored notification ACLs and the caller's effective prefixed ACLs, not bare policy
//! names. Include system: names only when the credential passes Administration, mapping only
//! its effective scoped rights; all other callers match user: names only. This deliberately
//! differs from Nitro, where token callers matched nothing because their ACLs were unprefixed.
//! Empty notification ACLs do not match. List newest first; clear deletes
//! matching records whether read or unread, readall sets read=true and both return empty 204.
//! These bulk routes never include the system account, even for administrators.
//!
//! By-id read/delete/mark require a nonempty NotificationParams id. Scope to the caller's
//! account, additionally allowing the system account ONLY when the same credential also passes
//! Nitro's system notifications:read/delete/mark check respectively. An admin browser session
//! passes that extra check; a personal token or device with a similarly spelled user right does
//! not. Never infer system access from the user right. These by-id handlers intentionally do
//! not apply the list's ACL-intersection filter. Missing or unowned ids return 400 and never
//! fall back to another record. Mark returns the updated record, deletion returns {}.
//! Return stored nonce, ACLs and action strings without parsing or expanding actions; redact
//! private notification content from Debug. Ownership and the extra system check stay in the
//! later handlers; a system token alone cannot pass the account policy at the route gate.

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::notifications::{Notification, NotificationList};

use super::{account_right, limits, not_implemented};
use crate::registry::{Contract, Csrf, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    vec![
        Route::new(
            Method::Get,
            "/api/v1/notifications",
            account_right("notifications:read"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<NotificationList>()
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Get,
            "/api/v1/notifications/{id}",
            account_right("notifications:read"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<Notification>()
                .path_param("id", ParamType::String)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Delete,
            "/api/v1/notifications/{id}",
            account_right("notifications:delete"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<EmptyObject>()
                .path_param("id", ParamType::String)
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/notifications/{id}/read",
            account_right("notifications:mark"),
            Contract::new(ResponseKind::Json, &[200], limits(0))
                .response_shape::<Notification>()
                .path_param("id", ParamType::String)
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/notifications/clear",
            account_right("notifications:mark"),
            Contract::new(ResponseKind::Empty, &[204], limits(0))
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
        Route::new(
            Method::Post,
            "/api/v1/notifications/readall",
            account_right("notifications:mark"),
            Contract::new(ResponseKind::Empty, &[204], limits(0))
                .csrf(Csrf::Required)
                .no_store(),
            not_implemented,
        )
        .expect("the route is valid"),
    ]
}
