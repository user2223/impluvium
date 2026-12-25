// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/admin/users`: the list of accounts, and what an administrator does with the account of
//! somebody else: disable, enable and delete it, or make a link for a new password.
//!
//! The list requires the scoped system right `user:read`, so a system token can read it. Everything
//! else needs an administrator in the browser. What opens an account or destroys data also needs a
//! recent sign-in, while disabling an account works at once.

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::admin_users::{
    AccountLink, AdminUser, AdminUserList, LinkedAuthMethod,
};
use server_api_types::contracts::auth::AuthProvider;
use server_api_types::contracts::purge::{
    DependentGame, PurgeConfirmation, PurgeImpact, PurgePreview,
};
use server_api_types::dec64::DecU64;
use server_domain::ports::accounts::{AccountEntry, Accounts, ManageError};
use server_domain::ports::invitations::{Invitations, PasswordLinkError};
use server_domain::ports::purge::{self, PurgeToken};
use server_domain::principal::Role;
use server_domain::record_id::UserId;

use super::admin_auth::{actor, browser_admin, recent_admin, time};
use super::{JSON_BODY_LIMIT, admin_system, limits};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing,
    PathInput, bind,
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
    PostAdminUsersIdDisable {
        state: Arc<dyn Accounts>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/admin/users/{id}/disable",
        policy: browser_admin(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminUsersIdEnable {
        state: Arc<dyn Accounts>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/admin/users/{id}/enable",
        policy: recent_admin(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAdminUsersIdPurgeImpact {
        state: Arc<dyn Accounts>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: JsonReply<PurgePreview>,
        method: Method::Get,
        path: "/api/v1/admin/users/{id}/purge-impact",
        policy: recent_admin(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAdminUsersIdPurge {
        state: Arc<dyn Accounts>,
        params: PathInput<String, Id>,
        query: Nothing,
        body: JsonBody<PurgeConfirmation>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/admin/users/{id}/purge",
        policy: recent_admin(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

fn account(id: &str) -> Result<UserId, HttpError> {
    UserId::parse(id).ok_or_else(|| HttpError::new(ErrorCode::NotFound))
}

fn refused(error: ManageError) -> HttpError {
    HttpError::new(match error {
        ManageError::NoAccount => ErrorCode::NotFound,
        ManageError::OwnAccount => ErrorCode::OwnAccount,
        ManageError::SessionEnded => ErrorCode::Unauthenticated,
        ManageError::InvalidToken => ErrorCode::PurgeTokenInvalid,
        ManageError::Changed => ErrorCode::PurgeImpactChanged,
        ManageError::Unavailable => ErrorCode::NotReady,
    })
}

async fn disable(
    context: Context<PostAdminUsersIdDisable>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let by = actor(context.principal.principal(), context.headers);
    let disabled = context.state.disable(account(&id)?, by).await;
    disabled.map(|()| NoContent).map_err(refused)
}

async fn enable(
    context: Context<PostAdminUsersIdEnable>,
    id: String,
    (): (),
    (): (),
) -> Result<NoContent, HttpError> {
    let by = actor(context.principal.principal(), context.headers);
    let enabled = context.state.enable(account(&id)?, by).await;
    enabled.map(|()| NoContent).map_err(refused)
}

fn shown(preview: purge::PurgePreview) -> Result<PurgePreview, HttpError> {
    let count = |number| u32::try_from(number).unwrap_or(u32::MAX);
    match preview {
        purge::PurgePreview::Ready {
            impact,
            token,
            expires_at,
        } => Ok(PurgePreview::Ready {
            impact: PurgeImpact {
                games: count(impact.games),
                versions: count(impact.versions),
                users: count(impact.users),
                save_slots: count(impact.save_slots),
                save_revisions: count(impact.save_revisions),
                playtime_seconds: DecU64(impact.playtime_seconds),
                screenshots: count(impact.screenshots),
                collections: count(impact.collections),
                devices: count(impact.devices),
            },
            impact_token: token.secret().to_owned(),
            expires_at: time(expires_at),
        }),
        purge::PurgePreview::InUse(games) => Ok(PurgePreview::InUse {
            games: games
                .into_iter()
                .map(|game| DependentGame {
                    id: game.id.to_string(),
                    name: game.name,
                })
                .collect(),
        }),
        purge::PurgePreview::NotFound => Err(HttpError::new(ErrorCode::NotFound)),
        purge::PurgePreview::NotArchived => Err(HttpError::new(ErrorCode::NotArchived)),
    }
}

async fn preview(
    context: Context<GetAdminUsersIdPurgeImpact>,
    id: String,
    (): (),
    (): (),
) -> Result<JsonReply<PurgePreview>, HttpError> {
    let by = actor(context.principal.principal(), context.headers);
    let preview = context.state.preview_deletion(account(&id)?, by).await;
    shown(preview.map_err(refused)?).map(JsonReply)
}

async fn delete(
    context: Context<PostAdminUsersIdPurge>,
    id: String,
    (): (),
    body: PurgeConfirmation,
) -> Result<NoContent, HttpError> {
    let by = actor(context.principal.principal(), context.headers);
    let token = PurgeToken::new(body.impact_token);
    let deleted = context.state.delete(account(&id)?, token, by).await;
    deleted.map(|()| NoContent).map_err(refused)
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
    let by = actor(context.principal.principal(), context.headers);
    match context.state.make_password_link(account(&id)?, by).await {
        Ok(new) => Ok(JsonReply(AccountLink {
            link: new.address,
            expires: time(new.link.expires),
        })),
        Err(error) => Err(HttpError::new(match error {
            PasswordLinkError::NoAccount => ErrorCode::NotFound,
            PasswordLinkError::Disabled => ErrorCode::AccountDisabled,
            PasswordLinkError::OwnAccount => ErrorCode::OwnAccount,
            PasswordLinkError::SessionEnded => ErrorCode::Unauthenticated,
            PasswordLinkError::Unavailable => ErrorCode::NotReady,
        })),
    }
}

pub(super) fn routes(
    accounts: &Arc<dyn Accounts>,
    invitations: &Arc<dyn Invitations>,
) -> Vec<Route> {
    [
        bind::<GetAdminUsers>(Arc::clone(accounts), list),
        bind::<PostAdminUsersIdDisable>(Arc::clone(accounts), disable),
        bind::<PostAdminUsersIdEnable>(Arc::clone(accounts), enable),
        bind::<GetAdminUsersIdPurgeImpact>(Arc::clone(accounts), preview),
        bind::<PostAdminUsersIdPurge>(Arc::clone(accounts), delete),
        bind::<PostAdminUsersIdPasswordLink>(Arc::clone(invitations), make_password_link),
    ]
    .into_iter()
    .map(|route| route.expect("the route is valid"))
    .collect()
}
