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

use super::{account_right, limits};
use crate::registry::typed::{
    Id, JsonReply, NoContent, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetNotifications {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<NotificationList>,
        method: Method::Get,
        path: "/api/v1/notifications",
        policy: account_right("notifications:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetNotificationsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Notification>,
        method: Method::Get,
        path: "/api/v1/notifications/{id}",
        policy: account_right("notifications:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteNotificationsId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Delete,
        path: "/api/v1/notifications/{id}",
        policy: account_right("notifications:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostNotificationsIdRead {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<Notification>,
        method: Method::Post,
        path: "/api/v1/notifications/{id}/read",
        policy: account_right("notifications:mark"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostNotificationsClear {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/notifications/clear",
        policy: account_right("notifications:mark"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostNotificationsReadall {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/notifications/readall",
        policy: account_right("notifications:mark"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    vec![
        placeholder::<GetNotifications>().expect("the route is valid"),
        placeholder::<GetNotificationsId>().expect("the route is valid"),
        placeholder::<DeleteNotificationsId>().expect("the route is valid"),
        placeholder::<PostNotificationsIdRead>().expect("the route is valid"),
        placeholder::<PostNotificationsClear>().expect("the route is valid"),
        placeholder::<PostNotificationsReadall>().expect("the route is valid"),
    ]
}
