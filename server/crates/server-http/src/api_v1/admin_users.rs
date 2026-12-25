// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/users`: the list of accounts, one account, its removal, and a link with which
//! its owner chooses a new password.
//!
//! Reads require the scoped system right `user:read`; deletion requires `user:delete`.
//! Only finished admin browser sessions and system tokens with the scoped right pass.
//! Personal tokens, devices, store sessions and the setup token do not qualify.
//!
//! `DELETE /api/v1/admin/users/{id}` refuses an unknown id and never removes a fallback account.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::admin_users::{
    AccountLink, AdminUser, AdminUserList, LinkedAuthMethod, UserDeleted,
};
use server_api_types::contracts::auth::AuthProvider;
use server_api_types::contracts::user::UserAccount;
use server_domain::ports::accounts::{AccountEntry, Accounts};
use server_domain::ports::invitations::{Invitations, PasswordLinkError};
use server_domain::principal::Role;
use server_domain::record_id::UserId;

use super::admin_auth::{actor, recent_admin, time};
use super::{admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, Id, JsonReply, NoCookies, NoHeaders, Nothing, PathInput, bind,
    placeholder,
};
use crate::registry::{Csrf, Method, Route};

crate::endpoint! {
    GetAdminUsers {
        state: Arc<dyn Accounts>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AdminUserList>,
        method: Method::Get,
        path: "/api/v1/admin/users",
        policy: admin_system("user:read"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

fn listed(entry: AccountEntry) -> AdminUser {
    let AccountEntry {
        profile,
        disabled,
        has_password,
    } = entry;
    let password = has_password.then_some(LinkedAuthMethod {
        mec: AuthProvider::Simple,
    });
    AdminUser {
        admin: profile.role == Role::Admin,
        auth_mecs: password.into_iter().collect(),
        display_name: profile.display_name,
        email: profile.email,
        enabled: !disabled,
        id: profile.id.to_string(),
        profile_picture_object_id: profile.avatar.map(|avatar| avatar.to_string()),
        username: profile.username,
    }
}

async fn list(
    context: Context<GetAdminUsers>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<AdminUserList>, HttpError> {
    let accounts = context.state.accounts().await;
    let accounts = accounts.map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(AdminUserList(
        accounts.into_iter().map(listed).collect(),
    )))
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
        policy: admin_system("user:read"),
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
        policy: admin_system("user:delete"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminUsersIdPasswordLink {
        state: Arc<dyn Invitations>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<AccountLink>,
        method: Method::Post,
        path: "/api/v1/admin/users/{id}/password-link",
        policy: recent_admin(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn make_password_link(
    context: Context<PostAdminUsersIdPasswordLink>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<AccountLink>, HttpError> {
    let user = UserId::parse(&id).ok_or_else(|| HttpError::new(ErrorCode::NotFound))?;
    let by = actor(context.principal.principal(), context.headers);
    match context.state.make_password_link(user, by).await {
        Ok(new) => Ok(JsonReply(AccountLink {
            link: new.address,
            expires: time(new.link.expires),
        })),
        Err(error) => Err(HttpError::new(match error {
            PasswordLinkError::NoAccount => ErrorCode::NotFound,
            PasswordLinkError::Disabled => ErrorCode::AccountDisabled,
            PasswordLinkError::OwnAccount => ErrorCode::OwnAccount,
            PasswordLinkError::Unavailable => ErrorCode::NotReady,
        })),
    }
}

pub(super) fn routes(
    accounts: &Arc<dyn Accounts>,
    invitations: &Arc<dyn Invitations>,
) -> Vec<Route> {
    let list =
        bind::<GetAdminUsers>(Arc::clone(accounts), list).expect("the account list route is valid");
    let one = placeholder::<GetAdminUsersId>().expect("the account route is valid");
    let remove = placeholder::<DeleteAdminUsersId>().expect("the account removal route is valid");
    let link = bind::<PostAdminUsersIdPasswordLink>(Arc::clone(invitations), make_password_link)
        .expect("the route of the password link is valid");
    vec![list, one, remove, link]
}
