// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/user`: the signed-in account, its devices and its second factors.
//!
//! Who may call follows the rules of the handlers they replace:
//!
//! - The account pages that change nothing about security (the profile of an account, the list
//!   of devices) name a right, so a token can be given it and the store window of the desktop
//!   client keeps what it shows. Only the profile of an account is part of the store window.
//! - The overview of sign-in methods, second factors and tokens is for a browser session only.
//! - Adding or removing a second factor needs a browser session with a recent sign-in: any
//!   sign-in at most 600 seconds ago counts, the first one of the session included. Today's
//!   handlers ask for a repeated confirmation instead; counting the first sign-in is a
//!   deliberate change.
//! - Changing the password needs a browser session and the current password.
//! - `GET /api/v1/user` answers `null` to a caller that is not signed in, and the web interface
//!   relies on that. It also answers `null` to a session that still owes its second factor and
//!   to a caller without `profile:read`; a browser session or the store window that holds the
//!   right gets the account, and so will a personal token that holds `profile:read` once tokens
//!   exist. A service token has no account and gets `null`. A policy cannot say "answer nothing",
//!   so the route is public and its handler applies these rules.
//!
//! Rules for the handlers that come later:
//!
//! - The delete routes (`DELETE /api/v1/user/client/{id}`, `DELETE /api/v1/user/mfa/webauthn`)
//!   stay within the account of the caller, refuse an id that is unknown there, and never delete
//!   a fallback element when the id matches nothing.
//! - Routes guarded by a named account right require an account session, personal token or
//!   device; the policy gate refuses service tokens even when they hold that right.
//! - `POST /api/v1/user/mfa/totp/start` and `GET /api/v1/user` are marked `no_store`: the
//!   first answers the secret of the authenticator app, the second the account of the caller.
//! - The `created` field of a passkey is a timestamp string; the handler converts the
//!   milliseconds it stores today. This is a deliberate change of the wire form.

use std::sync::Arc;

use server_api_types::contracts::auth::TotpRequest;
use server_api_types::contracts::user::{
    ClientList, CurrentUser, MfaStatus, PasskeyDelete, PasskeyName, PasswordChangeRequest,
    SuperlevelStatus, TotpSetup, UserAccount, UserAuth, UserProfile, WebAuthnCreationOptions,
    WebAuthnRegistration,
};
use server_api_types::{ErrorCode, FieldError};
use server_domain::policy::{Decision, MfaLevel, Policy, Requirement, Right, SessionKind};
use server_domain::ports::accounts::{
    Accounts, PasswordChange, PasswordChangeError, TypedPassword,
};
use server_domain::principal::{Principal, Role};

use super::auth::session_cookie;
use super::{JSON_BODY_LIMIT, account_right, limits, public, session_only};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, Id, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders, Nothing,
    PathInput, WithSession, bind, placeholder,
};
use crate::registry::{Csrf, Method, Route};

const PROFILE_RIGHT: &str = "profile:read";
const CLIENTS_READ_RIGHT: &str = "clients:read";
const CLIENTS_REVOKE_RIGHT: &str = "clients:revoke";

/// How long after any sign-in, the first one included, a second factor may be changed, in
/// seconds.
pub(super) const SUPERLEVEL_SECS: u32 = 10 * 60;

fn with_right(name: &'static str) -> Policy {
    account_right(name)
}

/// A browser session whose sign-in is at most [`SUPERLEVEL_SECS`] old.
fn recent_sign_in() -> Policy {
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Interactive)
            .require_mfa(MfaLevel::Completed)
            .require_fresh_login_within(SUPERLEVEL_SECS)
            .expect("the freshness is not zero"),
    )
}

crate::endpoint! {
    GetUser {
        state: Arc<dyn Accounts>,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<CurrentUser>,
        method: Method::Get,
        path: "/api/v1/user",
        policy: public(
            "answers the account of the caller, or null when nobody is signed in; the web interface asks before it knows who is there",
        ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

async fn get_user(
    context: Context<GetUser>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<CurrentUser>, HttpError> {
    let principal = context.principal.principal();
    let right = Right::new(PROFILE_RIGHT).expect("the right is valid");
    let account = match principal {
        Principal::Session(session) if principal.rights().contains(right) => session.account(),
        _ => None,
    };
    let Some(id) = account else {
        return Ok(JsonReply(CurrentUser(None)));
    };
    let profile = context
        .state
        .profile(id)
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    Ok(JsonReply(CurrentUser(profile.map(|profile| UserAccount {
        admin: profile.role == Role::Admin,
        display_name: profile.display_name,
        email: profile.email,
        // A session of a disabled account does not get here.
        enabled: true,
        id: profile.id.to_string(),
        profile_picture_object_id: profile.avatar.map(|avatar| avatar.to_string()),
        username: profile.username,
    }))))
}

crate::endpoint! {
    PostUserPassword {
        state: Arc<dyn Accounts>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<PasswordChangeRequest>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: WithSession<NoContent>,
        method: Method::Post,
        path: "/api/v1/user/password",
        policy: session_only(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn change_password(
    context: Context<PostUserPassword>,
    (): (),
    (): (),
    body: PasswordChangeRequest,
) -> Result<WithSession<NoContent>, HttpError> {
    let Principal::Session(session) = context.principal.principal() else {
        return Err(HttpError::new(ErrorCode::Unauthenticated));
    };
    let (Some(user), Some(session)) = (session.account(), session.key()) else {
        return Err(HttpError::new(ErrorCode::Unauthenticated));
    };
    let change = PasswordChange {
        user,
        session,
        current: TypedPassword(body.current_password),
        new: TypedPassword(body.new_password),
        address: context.headers.address,
    };
    let invalid = |field, code| {
        HttpError::with_fields(
            ErrorCode::InvalidRequestBody,
            vec![FieldError::new(field, code)],
        )
    };
    match context.state.change_password(change).await {
        Ok(session) => Ok(WithSession(NoContent, session_cookie(session))),
        Err(error) => Err(match error {
            PasswordChangeError::WrongPassword => invalid("currentPassword", "wrong"),
            PasswordChangeError::TooShort => invalid("newPassword", "too_short"),
            PasswordChangeError::TooManyAttempts { retry_after_secs } => {
                HttpError::new(ErrorCode::TooManyAttempts).retry_after(retry_after_secs)
            }
            PasswordChangeError::SessionEnded => HttpError::new(ErrorCode::Unauthenticated),
            // The web interface tells these two apart: after the first one it
            // says that the password may have changed.
            PasswordChangeError::OutcomeUnknown => HttpError::new(ErrorCode::InternalError),
            PasswordChangeError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

crate::endpoint! {
    GetUserId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<UserProfile>,
        method: Method::Get,
        path: "/api/v1/user/{id}",
        policy: with_right(PROFILE_RIGHT),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetUserAuth {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<UserAuth>,
        method: Method::Get,
        path: "/api/v1/user/auth",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetUserClient {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<ClientList>,
        method: Method::Get,
        path: "/api/v1/user/client",
        policy: with_right(CLIENTS_READ_RIGHT),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteUserClientId {
        state: (),
        params: PathInput<String, Id>,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/user/client/{id}",
        policy: with_right(CLIENTS_REVOKE_RIGHT),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetUserMfa {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<MfaStatus>,
        method: Method::Get,
        path: "/api/v1/user/mfa",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostUserMfaTotpStart {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<TotpSetup>,
        method: Method::Post,
        path: "/api/v1/user/mfa/totp/start",
        policy: recent_sign_in(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

crate::endpoint! {
    PostUserMfaTotpFinish {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<TotpRequest>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/user/mfa/totp/finish",
        policy: recent_sign_in(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostUserMfaWebauthnStart {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<PasskeyName>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<WebAuthnCreationOptions>,
        method: Method::Post,
        path: "/api/v1/user/mfa/webauthn/start",
        policy: recent_sign_in(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostUserMfaWebauthnFinish {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<WebAuthnRegistration>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/user/mfa/webauthn/finish",
        policy: recent_sign_in(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    DeleteUserMfaWebauthn {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<PasskeyDelete>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Delete,
        path: "/api/v1/user/mfa/webauthn",
        policy: recent_sign_in(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetUserSuperlevel {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<SuperlevelStatus>,
        method: Method::Get,
        path: "/api/v1/user/superlevel",
        policy: session_only(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

/// Whether the actions that need a recent sign-in are open right now.
async fn superlevel(
    context: Context<GetUserSuperlevel>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<SuperlevelStatus>, HttpError> {
    let is_recent = recent_sign_in().decide(context.principal.principal()) == Decision::Allow;
    Ok(JsonReply(SuperlevelStatus(is_recent)))
}

pub(super) fn routes(accounts: &Arc<dyn Accounts>) -> Vec<Route> {
    let mut routes = Vec::new();
    let mut add = |route: Result<Route, crate::registry::RegistryError>| {
        routes.push(route.expect("the route is valid"));
    };
    add(bind::<GetUser>(Arc::clone(accounts), get_user));
    add(bind::<PostUserPassword>(
        Arc::clone(accounts),
        change_password,
    ));
    add(placeholder::<GetUserId>());
    add(placeholder::<GetUserAuth>());
    add(placeholder::<GetUserClient>());
    add(placeholder::<DeleteUserClientId>());
    add(placeholder::<GetUserMfa>());
    add(placeholder::<PostUserMfaTotpStart>());
    add(placeholder::<PostUserMfaTotpFinish>());
    add(placeholder::<PostUserMfaWebauthnStart>());
    add(placeholder::<PostUserMfaWebauthnFinish>());
    add(placeholder::<DeleteUserMfaWebauthn>());
    // The handler today answers every method; only the web interface's `GET` is kept.
    add(bind::<GetUserSuperlevel>((), superlevel));
    routes
}
