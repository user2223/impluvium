// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `/api/v1/auth`: sign-in methods, second factors, single sign-on, passkeys and registration.
//!
//! Routes that start or finish a sign-in carry the session cookie: see
//! [`WithSession`].

use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::auth::{
    AuthInfo, MfaMethods, OidcCallbackQuery, OidcLogoutForm, OidcLogoutResponse, SigninRequest,
    SigninResponse, SignupAccount, SignupInvitation, SignupQuery, SignupRequest, TotpRequest,
    WebAuthnAssertion, WebAuthnRequestOptions,
};
use server_domain::policy::{MfaLevel, Policy, Requirement, SessionKind};

use super::{JSON_BODY_LIMIT, limits, public};
use crate::registry::typed::{
    FormBody, JsonBody, JsonReply, NoCookies, NoHeaders, Nothing, QueryInput, Redirect,
    WithSession, placeholder,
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

crate::endpoint! {
    GetAuth {
        state: (),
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
        no_store: false,
        query_fields: [],
    }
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
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<SigninRequest>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: WithSession<JsonReply<SigninResponse>>,
        method: Method::Post,
        path: "/api/v1/auth/signin/simple",
        policy: public("signs in with a name and a password"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

crate::endpoint! {
    GetAuthSignupSimple {
        state: (),
        params: Nothing,
        query: QueryInput<SignupQuery>,
        body: Nothing,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<SignupInvitation>,
        method: Method::Get,
        path: "/api/v1/auth/signup/simple",
        policy: public(
            "shows the registration page what its invitation fixes; the invitation id is the secret",
        ),
        limits: limits(0),
        csrf: Csrf::NotApplicable,
        no_store: true,
        query_fields: [scalar("id", ParamType::String)],
    }
}

crate::endpoint! {
    PostAuthSignupSimple {
        state: (),
        params: Nothing,
        query: Nothing,
        body: JsonBody<SignupRequest>,
        headers: NoHeaders,
        cookies: NoCookies,
        reply: JsonReply<SignupAccount>,
        method: Method::Post,
        path: "/api/v1/auth/signup/simple",
        policy: public("registers an account with an invitation; the invitation id is the secret"),
        limits: limits(JSON_BODY_LIMIT),
        csrf: Csrf::Required,
        no_store: false,
        query_fields: [],
    }
}

pub(super) fn routes() -> Vec<Route> {
    let mut routes = Vec::new();
    let mut add = |route: Result<Route, crate::registry::RegistryError>| {
        routes.push(route.expect("the route is valid"));
    };
    add(placeholder::<GetAuth>());
    add(placeholder::<GetAuthMfa>());
    add(placeholder::<PostAuthMfaTotp>());
    add(placeholder::<PostAuthMfaWebauthnStart>());
    add(placeholder::<PostAuthMfaWebauthnFinish>());
    add(placeholder::<GetAuthOidcCallback>());
    add(placeholder::<PostAuthOidcLogout>());
    add(placeholder::<PostAuthPasskeyStart>());
    add(placeholder::<PostAuthPasskeyFinish>());
    add(placeholder::<PostAuthSigninSimple>());
    add(placeholder::<GetAuthSignupSimple>());
    add(placeholder::<PostAuthSignupSimple>());
    routes
}
