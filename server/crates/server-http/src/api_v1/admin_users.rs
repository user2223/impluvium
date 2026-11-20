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

use super::{admin_system, limits, not_implemented};
use crate::registry::{Contract, Csrf, Method, ParamType, ResponseKind, Route};

pub(super) fn routes() -> Vec<Route> {
    let list = Route::new(
        Method::Get,
        "/api/v1/admin/users",
        admin_system("user:read", false),
        Contract::new(ResponseKind::Json, &[200], limits(0)).response_shape::<AdminUserList>(),
        not_implemented,
    )
    .expect("the account list route is valid");
    let one = Route::new(
        Method::Get,
        "/api/v1/admin/users/{id}",
        admin_system("user:read", false),
        Contract::new(ResponseKind::Json, &[200], limits(0))
            .path_param("id", ParamType::String)
            .response_shape::<UserAccount>(),
        not_implemented,
    )
    .expect("the account route is valid");
    let remove = Route::new(
        Method::Delete,
        "/api/v1/admin/users/{id}",
        admin_system("user:delete", false),
        Contract::new(ResponseKind::Json, &[200], limits(0))
            .path_param("id", ParamType::String)
            .response_shape::<UserDeleted>()
            .csrf(Csrf::Required),
        not_implemented,
    )
    .expect("the account removal route is valid");
    vec![list, one, remove]
}
