// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/auth`: sign-in methods, second factors, single sign-on, passkeys and registration.
//!
//! Routes that start or finish a sign-in carry the session cookie: see
//! [`WithSession`].

use std::sync::Arc;

use server_api_types::ErrorCode;
use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::auth::{
    AuthInfo, AuthProvider, LinkInfo, LinkKind, LinkPasswordRequest, LinkRequest, MfaMethods,
    OidcCallbackQuery, OidcLogoutForm, OidcLogoutResponse, RegistrationRequest, SigninRequest,
    SigninResponse, SigninResult, TotpRequest, WebAuthnAssertion, WebAuthnRequestOptions,
};
use server_domain::policy::{MfaLevel, Policy, Requirement, SessionKind};
use server_domain::ports::accounts::{
    Accounts, NewAccount, SessionKey, SignInAttempt, SignInError, StartedSession, TypedPassword,
};
use server_domain::ports::invitations::{
    Invitations, LinkError, LinkPurpose, NewPassword, Registration,
};
use server_domain::principal::Principal;

use super::{JSON_BODY_LIMIT, invalid_fields, limits, public};
use crate::error::HttpError;
use crate::registry::typed::{
    ClientAddress, Context, FormBody, JsonBody, JsonReply, NoContent, NoCookies, NoHeaders,
    Nothing, QueryInput, Redirect, SessionAction, WithSession, bind, placeholder,
};
use crate::registry::{Csrf, Method, ParamType, Route};

/// A browser session whose password step is done and whose second factor is still missing.
fn mfa_pending() -> Policy {
    Policy::protected(
        Requirement::authenticated()
            .require_session(SessionKind::Interactive)
            .require_mfa(MfaLevel::Pending),
    )
}

type State = Arc<dyn Accounts>;

crate::endpoint! {
    GetAuth {
        state: State,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<AuthInfo>,
        method: Method::Get,
        path: "/api/v1/auth",
        policy: public("tells the sign-in page which methods are on"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [],
    }
}

async fn get_auth(
    context: Context<GetAuth>,
    (): (),
    (): (),
    (): (),
) -> Result<JsonReply<AuthInfo>, HttpError> {
    Ok(JsonReply(AuthInfo {
        enabled_auth_providers: vec![AuthProvider::Simple],
        oidc_provider_name: None,
        setup_required: context.state.setup_required(),
    }))
}

crate::endpoint! {
    GetAuthMfa {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<MfaMethods>,
        method: Method::Get,
        path: "/api/v1/auth/mfa",
        policy: mfa_pending(),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthMfaTotp {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<TotpRequest>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Post,
        path: "/api/v1/auth/mfa/totp",
        policy: mfa_pending(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthMfaWebauthnStart {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<WebAuthnRequestOptions>,
        method: Method::Post,
        path: "/api/v1/auth/mfa/webauthn/start",
        policy: mfa_pending(),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthMfaWebauthnFinish {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<WebAuthnAssertion>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<EmptyObject>,
        method: Method::Post,
        path: "/api/v1/auth/mfa/webauthn/finish",
        policy: mfa_pending(),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAuthOidcCallback {
        state: (),
        params: Nothing,
        query: QueryInput<OidcCallbackQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: WithSession<Redirect>,
        method: Method::Get,
        path: "/api/v1/auth/oidc/callback",
        policy: public("the address the identity provider sends the browser back to after sign-in"),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: false,
        query_fields: [scalar("code", ParamType::String), scalar("state", ParamType::String)],
    }
}

crate::endpoint! {
    PostAuthOidcLogout {
        state: (),
        params: Nothing,
        query: Nothing,
        body: FormBody<OidcLogoutForm>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<OidcLogoutResponse>,
        method: Method::Post,
        path: "/api/v1/auth/oidc/logout",
        policy: public(
            "the back-channel notification of the identity provider; the signed logout token is the proof",
        ),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Exempt(
                "the identity provider posts from its own server and sends no browser origin",
            ),
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthPasskeyStart {
        state: (),
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: WithSession<JsonReply<WebAuthnRequestOptions>>,
        method: Method::Post,
        path: "/api/v1/auth/passkey/start",
        policy: public("starts a sign-in with a passkey, before any account is known"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthPasskeyFinish {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<WebAuthnAssertion>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: WithSession<JsonReply<EmptyObject>>,
        method: Method::Post,
        path: "/api/v1/auth/passkey/finish",
        policy: public("completes a sign-in with a passkey; the signed answer is the proof"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    PostAuthSigninSimple {
        state: State,
        params: Nothing,
        query: Nothing,
        body: JsonBody<SigninRequest>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: WithSession<JsonReply<SigninResponse>>,
        method: Method::Post,
        path: "/api/v1/auth/signin/simple",
        policy: public("signs in with a name and a password"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

/// The session that the browser presented, if it is still valid.
fn current_session(principal: &Principal) -> Option<SessionKey> {
    match principal {
        Principal::Session(session) => session.key(),
        _ => None,
    }
}

/// The cookie of a session that has just begun.
pub(super) fn session_cookie(session: StartedSession) -> SessionAction {
    SessionAction::Set {
        token: session.token,
        max_age_secs: session.lifetime_secs,
    }
}

async fn sign_in(
    context: Context<PostAuthSigninSimple>,
    (): (),
    (): (),
    body: SigninRequest,
) -> Result<WithSession<JsonReply<SigninResponse>>, HttpError> {
    let attempt = SignInAttempt {
        username: body.username,
        password: TypedPassword(body.password),
        remember: body.remember_me.unwrap_or(false),
        address: context.headers.address,
        is_proxy: context.headers.is_proxy,
        previous: current_session(context.principal.principal()),
    };
    match context.state.sign_in(attempt).await {
        Ok(session) => {
            let answer = SigninResponse {
                result: SigninResult::Signin,
                user_id: session.user.to_string(),
            };
            Ok(WithSession(JsonReply(answer), session_cookie(session)))
        }
        Err(error) => Err(match error {
            SignInError::WrongPassword => HttpError::new(ErrorCode::InvalidUsernameOrPassword),
            SignInError::Disabled => HttpError::new(ErrorCode::AccountDisabled),
            SignInError::SecondFactor => HttpError::new(ErrorCode::SecondFactorUnavailable),
            SignInError::TooManyAttempts { retry_after_secs } => {
                HttpError::new(ErrorCode::TooManyAttempts).retry_after(retry_after_secs)
            }
            SignInError::Unavailable => HttpError::new(ErrorCode::NotReady),
        }),
    }
}

crate::endpoint! {
    PostAuthSignout {
        state: State,
        params: Nothing,
        query: Nothing,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: WithSession<NoContent>,
        method: Method::Post,
        path: "/api/v1/auth/signout",
        policy: public("ends the session of the browser; without one it answers the same"),
        limits: limits(0),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

/// Removes the cookie only after the session has ended. After a failure the
/// person is still signed in, sees that, and can try again.
async fn sign_out(
    context: Context<PostAuthSignout>,
    (): (),
    (): (),
    (): (),
) -> Result<WithSession<NoContent>, HttpError> {
    if let Some(session) = current_session(context.principal.principal()) {
        context
            .state
            .sign_out(session)
            .await
            .map_err(|_| HttpError::new(ErrorCode::NotReady))?;
    }
    Ok(WithSession(NoContent, SessionAction::Clear))
}

crate::endpoint! {
    PostAuthLink {
        state: Arc<dyn Invitations>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<LinkRequest>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<LinkInfo>,
        method: Method::Post,
        path: "/api/v1/auth/link",
        policy: public("tells a page what its link is for and has decided; the code is the secret"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn open_link(
    context: Context<PostAuthLink>,
    (): (),
    (): (),
    body: LinkRequest,
) -> Result<JsonReply<LinkInfo>, HttpError> {
    let purpose = context
        .state
        .purpose(TypedPassword(body.code))
        .await
        .map_err(|_| HttpError::new(ErrorCode::NotReady))?
        .ok_or_else(|| HttpError::new(ErrorCode::InvalidInvite))?;
    Ok(JsonReply(match purpose {
        LinkPurpose::NewAccount(terms) => LinkInfo {
            kind: LinkKind::Invitation,
            username: terms.username,
            email: terms.email,
        },
        LinkPurpose::NewPassword { username, .. } => LinkInfo {
            kind: LinkKind::Password,
            username: Some(username),
            email: None,
        },
    }))
}

crate::endpoint! {
    PostAuthLinkAccount {
        state: Arc<dyn Invitations>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<RegistrationRequest>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/auth/link/account",
        policy: public("creates an account with an invitation; the code is the secret"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

fn link_error(error: LinkError) -> HttpError {
    match error {
        LinkError::InvalidCode => HttpError::new(ErrorCode::InvalidInvite),
        LinkError::Invalid(fields) => invalid_fields(fields),
        LinkError::UsernameTaken => HttpError::new(ErrorCode::UsernameTaken),
        LinkError::TooManyAttempts { retry_after_secs } => {
            HttpError::new(ErrorCode::TooManyAttempts).retry_after(retry_after_secs)
        }
        LinkError::Unavailable => HttpError::new(ErrorCode::NotReady),
    }
}

/// Starts no session: the person signs in afterwards.
async fn register(
    context: Context<PostAuthLinkAccount>,
    (): (),
    (): (),
    body: RegistrationRequest,
) -> Result<NoContent, HttpError> {
    let registration = Registration {
        code: TypedPassword(body.code),
        account: NewAccount {
            username: body.username,
            email: body.email,
            display_name: body.display_name,
        },
        password: TypedPassword(body.password),
        address: context.headers.address,
    };
    let registered = context.state.register(registration).await;
    registered.map(|()| NoContent).map_err(link_error)
}

crate::endpoint! {
    PostAuthLinkPassword {
        state: Arc<dyn Invitations>,
        params: Nothing,
        query: Nothing,
        body: JsonBody<LinkPasswordRequest>,
        headers: ClientAddress,
        cookies: NoCookies,
        reply: NoContent,
        method: Method::Post,
        path: "/api/v1/auth/link/password",
        policy: public("sets a new password with a link from an administrator; the code is the secret"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: true,
        query_fields: [],
    }
}

async fn set_password(
    context: Context<PostAuthLinkPassword>,
    (): (),
    (): (),
    body: LinkPasswordRequest,
) -> Result<NoContent, HttpError> {
    let new = NewPassword {
        code: TypedPassword(body.code),
        password: TypedPassword(body.password),
        address: context.headers.address,
    };
    let set = context.state.set_password(new).await;
    set.map(|()| NoContent).map_err(link_error)
}

pub(super) fn routes(accounts: &State, invitations: &Arc<dyn Invitations>) -> Vec<Route> {
    let mut routes = Vec::new();
    let mut add = |route: Result<Route, crate::registry::RegistryError>| {
        routes.push(route.expect("the route is valid"));
    };
    add(bind::<GetAuth>(Arc::clone(accounts), get_auth));
    add(placeholder::<GetAuthMfa>());
    add(placeholder::<PostAuthMfaTotp>());
    add(placeholder::<PostAuthMfaWebauthnStart>());
    add(placeholder::<PostAuthMfaWebauthnFinish>());
    add(placeholder::<GetAuthOidcCallback>());
    add(placeholder::<PostAuthOidcLogout>());
    add(placeholder::<PostAuthPasskeyStart>());
    add(placeholder::<PostAuthPasskeyFinish>());
    add(bind::<PostAuthSigninSimple>(Arc::clone(accounts), sign_in));
    add(bind::<PostAuthSignout>(Arc::clone(accounts), sign_out));
    add(bind::<PostAuthLink>(Arc::clone(invitations), open_link));
    add(bind::<PostAuthLinkAccount>(
        Arc::clone(invitations),
        register,
    ));
    add(bind::<PostAuthLinkPassword>(
        Arc::clone(invitations),
        set_password,
    ));
    routes
}
