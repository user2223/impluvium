// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/users`: the list of accounts, one account and its removal.
//!
//! Reads require the scoped system right `user:read`; deletion requires `user:delete`.
//! Only finished admin browser sessions and system tokens with the scoped right pass.
//! Personal tokens, devices, store sessions and the setup token do not qualify.
//!
//! `DELETE /api/v1/admin/users/{id}` refuses an unknown id and never removes a fallback account.

use server_api_types::contracts::admin_users::{AdminUserList, UserDeleted};
use server_api_types::contracts::user::UserAccount;

use super::{admin_system, limits};
use crate::registry::typed::{
    Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminUsers {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminUserList>,
        method: Method::Get,
        path: "/api/v1/admin/users",
        policy: admin_system("user:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminUsersId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<UserAccount>,
        method: Method::Get,
        path: "/api/v1/admin/users/{id}",
        policy: admin_system("user:read", false),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteAdminUsersId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<UserDeleted>,
        method: Method::Delete,
        path: "/api/v1/admin/users/{id}",
        policy: admin_system("user:delete", false),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    let list = placeholder::<GetAdminUsers>().expect("the account list route is valid");
    let one = placeholder::<GetAdminUsersId>().expect("the account route is valid");
    let remove = placeholder::<DeleteAdminUsersId>().expect("the account removal route is valid");
    vec![list, one, remove]
}
