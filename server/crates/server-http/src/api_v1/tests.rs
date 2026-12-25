// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode};
use server_domain::credential::{BoxFuture, Credential, CredentialError, CredentialPort};
use server_domain::permissions::{RightSet, role_rights};
use server_domain::policy::Right;
use server_domain::principal::{
    Principal, Role, Session, SessionClass, SessionStage, Token, TokenKind,
};
use tower::ServiceExt;

use super::{routes, sockets};
use crate::auth::{ExternalOrigin, PeerAddress, Scheme, SecurityContext};
use crate::proxy::TrustedProxies;
use crate::registry::{self, Registry, Services};
use crate::router::{AppOptions, build_with};

const SESSION: &str = "__Host-impluvium_session";
const ORIGIN: &str = "https://app.example.test";
const PAIRING_CLAIM: &str = "/api/v1/client/auth";

#[path = "accounts_tests.rs"]
mod accounts_tests;
#[path = "admin_catalog_tests.rs"]
mod admin_catalog_tests;
#[path = "admin_rest_tests.rs"]
mod admin_rest_tests;
#[path = "catalog_tests.rs"]
mod catalog_tests;
#[path = "events_tests.rs"]
mod events_tests;
#[path = "invitations_tests.rs"]
mod invitations_tests;
#[path = "news_tests.rs"]
mod news_tests;
#[path = "tasks_tests.rs"]
mod tasks_tests;

struct Table(HashMap<&'static str, Principal>);

impl CredentialPort for Table {
    fn resolve<'a>(
        &'a self,
        credential: &'a Credential,
    ) -> BoxFuture<'a, Result<Principal, CredentialError>> {
        let answer = self
            .0
            .get(credential.secret())
            .cloned()
            .ok_or(CredentialError::Unknown);
        Box::pin(async move { answer })
    }
}

fn session(role: Role, stage: SessionStage) -> Principal {
    Principal::Session(Session::synthetic(role, stage, SessionClass::Browser, 5))
}

fn token(granted: &[&'static str], owner: RightSet) -> Principal {
    let granted: Vec<Right> = granted.iter().map(|n| Right::new(n).unwrap()).collect();
    Principal::Token(Token::new(
        TokenKind::Service,
        &RightSet::from_rights(&granted),
        &owner,
    ))
}

fn personal_token(granted: &[&'static str], owner: RightSet) -> Principal {
    let granted: Vec<Right> = granted.iter().map(|n| Right::new(n).unwrap()).collect();
    Principal::Token(Token::new(
        TokenKind::Personal,
        &RightSet::from_rights(&granted),
        &owner,
    ))
}

fn table() -> Table {
    let done = SessionStage::Authenticated;
    let mut entries = HashMap::new();
    entries.insert("user", session(Role::User, done));
    entries.insert("admin", session(Role::Admin, done));
    entries.insert("pending", session(Role::User, SessionStage::MfaPending));
    entries.insert(
        "admin-pending",
        session(Role::Admin, SessionStage::MfaPending),
    );
    entries.insert(
        "tok-settings",
        token(&["settings:read"], role_rights(Role::User)),
    );
    entries.insert("tok-emoji", token(&["emoji:read"], role_rights(Role::User)));
    entries.insert(
        "tok-notifications-read",
        personal_token(&["notifications:read"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-notifications-listen",
        personal_token(&["notifications:listen"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-system-data-listen",
        personal_token(&["system-data:listen"], role_rights(Role::User)),
    );
    entries.insert(
        "service-notifications-listen",
        token(&["notifications:listen"], role_rights(Role::User)),
    );
    entries.insert(
        "store",
        Principal::Session(Session::synthetic(
            Role::User,
            SessionStage::Authenticated,
            SessionClass::Store,
            5,
        )),
    );
    entries.insert(
        "tok-library-add",
        personal_token(&["library:add"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-library-remove",
        personal_token(&["library:remove"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-collection-add",
        personal_token(&["collections:add"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-admin",
        token(&["admin:manage"], role_rights(Role::Admin)),
    );
    entries.insert(
        "tok-profile",
        token(&["profile:read"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-clients",
        token(&["clients:read"], role_rights(Role::User)),
    );
    entries.insert(
        "tok-revoke",
        token(&["clients:revoke"], role_rights(Role::User)),
    );
    // A browser session whose sign-in is older than the ten minutes a second factor may be
    // changed in.
    entries.insert(
        "old",
        Principal::Session(Session::synthetic(
            Role::User,
            SessionStage::Authenticated,
            SessionClass::Browser,
            601,
        )),
    );
    entries.insert(
        "old-admin",
        Principal::Session(Session::synthetic(
            Role::Admin,
            SessionStage::Authenticated,
            SessionClass::Browser,
            601,
        )),
    );
    let admin_rights = role_rights(Role::Admin);
    entries.insert("tok-user-read", token(&["user:read"], admin_rights.clone()));
    entries.insert(
        "tok-user-delete",
        token(&["user:delete"], admin_rights.clone()),
    );
    let names: Vec<&'static str> = admin_rights
        .iter()
        .map(|right| right.as_str())
        .filter(|name| *name != "admin:manage")
        .collect();
    entries.insert("tok-catalog-admin", token(&names, admin_rights.clone()));
    entries.insert(
        "tok-catalog-personal",
        Principal::Token(Token::new(
            TokenKind::Personal,
            &admin_rights,
            &admin_rights,
        )),
    );
    entries.insert(
        "device-catalog-admin",
        Principal::Device(server_domain::principal::Device::new(
            &admin_rights,
            &admin_rights,
        )),
    );
    entries.insert("tok-game-read", token(&["game:read"], admin_rights));
    Table(entries)
}

fn built() -> Registry {
    built_with(&Services::default())
}

fn built_with(services: &Services) -> Registry {
    let mut registry = Registry::new();
    for route in routes(services) {
        registry.register(route).unwrap();
    }
    for socket in sockets::routes() {
        registry.register_socket(socket).unwrap();
    }
    registry
}

fn router() -> Router {
    router_at(Scheme::Https)
}

fn router_at(scheme: Scheme) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(scheme, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    build_with(built(), context, &AppOptions::default()).into_router()
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn code(&self) -> String {
        let value: serde_json::Value = serde_json::from_slice(&self.body).unwrap();
        value["code"].as_str().unwrap().to_owned()
    }
}

/// An id for the `{id}` of a path template.
const ID: &str = "3f2b8c1e-0000-4000-8000-000000000000";

fn send(router: &Router, method: &str, target: &str, headers: &[(&str, String)]) -> Reply {
    let target = target.replace("{id}", ID);
    let mut builder = Request::builder()
        .method(method)
        .uri(target.as_str())
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))));
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    receive(router, builder.body(Body::empty()).unwrap())
}

fn receive(router: &Router, request: Request<Body>) -> Reply {
    let router = router.clone();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async move {
            let response = router.oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let bytes = to_bytes(body, usize::MAX).await.unwrap();
            Reply {
                status: parts.status,
                headers: parts.headers,
                body: bytes.to_vec(),
            }
        })
}

fn cache_control(reply: &Reply) -> Option<&str> {
    reply
        .headers
        .get("cache-control")
        .map(|value| value.to_str().unwrap())
}

fn cookie(value: &str) -> (&'static str, String) {
    ("cookie", format!("{SESSION}={value}"))
}

fn bearer(value: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {value}"))
}

fn origin() -> (&'static str, String) {
    ("origin", ORIGIN.to_owned())
}

/// Calls a route with the same-origin evidence normally sent by browsers.
fn call(router: &Router, method: &str, path: &str, credential: Option<(&str, String)>) -> Reply {
    let mut headers: Vec<(&str, String)> = credential.into_iter().collect();
    if method != "GET" {
        headers.push(origin());
    } else if path.split('?').next() == Some(PAIRING_CLAIM) {
        headers.push(("sec-fetch-site", "same-origin".to_owned()));
    }
    if method == "POST"
        && (path.ends_with("/metadata")
            || path.ends_with("/banner")
            || path.ends_with("/icon")
            || path == "/api/v1/admin/game/image"
            || path == "/api/v1/admin/settings/logo"
            || path == "/api/v1/admin/news")
    {
        headers.push((
            "content-type",
            "multipart/form-data; boundary=fixture".to_owned(),
        ));
    }
    send(router, method, path, &headers)
}

/// Method, path of every route here, with whether it is public.
const ROUTES: [(&str, &str, bool); 147] = [
    ("GET", PAIRING_CLAIM, false),
    ("POST", "/api/v1/client/auth/callback", false),
    ("GET", "/api/v1/client/auth/code", false),
    ("POST", "/api/v1/client/auth/code", false),
    ("GET", "/api/v1/news", false),
    ("GET", "/api/v1/news/{id}", false),
    ("GET", "/api/v1/notifications", false),
    ("GET", "/api/v1/notifications/{id}", false),
    ("DELETE", "/api/v1/notifications/{id}", false),
    ("POST", "/api/v1/notifications/{id}/read", false),
    ("POST", "/api/v1/notifications/clear", false),
    ("POST", "/api/v1/notifications/readall", false),
    ("GET", "/api/v1/admin/news", false),
    ("POST", "/api/v1/admin/news", false),
    ("GET", "/api/v1/admin/news/{id}", false),
    ("DELETE", "/api/v1/admin/news/{id}", false),
    ("GET", "/api/v1/admin", true),
    ("GET", "/api/v1/admin/depot", false),
    ("POST", "/api/v1/admin/depot", false),
    ("POST", "/api/v1/admin/depot/upload", false),
    ("GET", "/api/v1/admin/groups", false),
    ("POST", "/api/v1/admin/groups", false),
    ("GET", "/api/v1/admin/groups/{id}", false),
    ("PATCH", "/api/v1/admin/groups/{id}", false),
    ("DELETE", "/api/v1/admin/groups/{id}", false),
    ("PATCH", "/api/v1/admin/groups/{id}/members", false),
    ("PATCH", "/api/v1/admin/groups/{id}/ratings", false),
    ("GET", "/api/v1/admin/home", false),
    ("GET", "/api/v1/admin/import/game", false),
    ("POST", "/api/v1/admin/import/game", false),
    ("GET", "/api/v1/admin/import/game/search", false),
    ("GET", "/api/v1/admin/import/massversion", false),
    ("POST", "/api/v1/admin/import/massversion", false),
    ("GET", "/api/v1/admin/import/version", false),
    ("POST", "/api/v1/admin/import/version", false),
    ("GET", "/api/v1/admin/import/version/preload", false),
    ("GET", "/api/v1/admin/search/game", false),
    ("GET", "/api/v1/admin/services", false),
    ("GET", "/api/v1/admin/settings/dummy-data", false),
    ("PATCH", "/api/v1/admin/settings", false),
    ("POST", "/api/v1/admin/settings/logo", false),
    ("GET", "/api/v1/admin/task", false),
    ("POST", "/api/v1/admin/task", false),
    ("GET", "/api/v1/admin/task/{id}", false),
    ("GET", "/api/v1/events", false),
    ("GET", "/api/v1", true),
    ("GET", "/api/v1/settings", false),
    ("POST", "/api/v1/setup", true),
    ("GET", "/api/v1/auth", true),
    ("GET", "/api/v1/auth/mfa", false),
    ("POST", "/api/v1/auth/mfa/totp", false),
    ("POST", "/api/v1/auth/mfa/webauthn/start", false),
    ("POST", "/api/v1/auth/mfa/webauthn/finish", false),
    ("GET", "/api/v1/auth/oidc/callback", true),
    ("POST", "/api/v1/auth/oidc/logout", true),
    ("POST", "/api/v1/auth/passkey/start", true),
    ("POST", "/api/v1/auth/passkey/finish", true),
    ("POST", "/api/v1/auth/signin/simple", true),
    ("POST", "/api/v1/auth/signout", true),
    ("POST", "/api/v1/auth/link", true),
    ("POST", "/api/v1/auth/link/account", true),
    ("POST", "/api/v1/auth/link/password", true),
    ("POST", "/api/v1/admin/users/{id}/password-link", false),
    ("GET", "/api/v1/admin/auth", false),
    ("GET", "/api/v1/admin/auth/invitation", false),
    ("POST", "/api/v1/admin/auth/invitation", false),
    ("DELETE", "/api/v1/admin/auth/invitation", false),
    ("GET", "/api/v1/user", true),
    ("POST", "/api/v1/user/password", false),
    ("GET", "/api/v1/user/{id}", false),
    ("GET", "/api/v1/user/auth", false),
    ("GET", "/api/v1/user/client", false),
    ("DELETE", "/api/v1/user/client/{id}", false),
    ("GET", "/api/v1/user/mfa", false),
    ("POST", "/api/v1/user/mfa/totp/start", false),
    ("POST", "/api/v1/user/mfa/totp/finish", false),
    ("POST", "/api/v1/user/mfa/webauthn/start", false),
    ("POST", "/api/v1/user/mfa/webauthn/finish", false),
    ("DELETE", "/api/v1/user/mfa/webauthn", false),
    ("GET", "/api/v1/user/superlevel", false),
    ("GET", "/api/v1/user/token", false),
    ("POST", "/api/v1/user/token", false),
    ("DELETE", "/api/v1/user/token/{id}", false),
    ("GET", "/api/v1/user/token/acls", false),
    ("GET", "/api/v1/token", true),
    ("GET", "/api/v1/admin/token", false),
    ("POST", "/api/v1/admin/token", false),
    ("DELETE", "/api/v1/admin/token/{id}", false),
    ("GET", "/api/v1/admin/token/acls", false),
    ("GET", "/api/v1/admin/users", false),
    ("POST", "/api/v1/admin/users/{id}/disable", false),
    ("POST", "/api/v1/admin/users/{id}/enable", false),
    ("GET", "/api/v1/admin/users/{id}/purge-impact", false),
    ("POST", "/api/v1/admin/users/{id}/purge", false),
    ("GET", "/api/v1/store", false),
    ("GET", "/api/v1/store/featured", false),
    ("GET", "/api/v1/store/tags", false),
    ("GET", "/api/v1/games/{id}", false),
    ("GET", "/api/v1/companies/{id}", false),
    ("GET", "/api/v1/tags/{id}", false),
    ("GET", "/api/v1/collection", false),
    ("POST", "/api/v1/collection", false),
    ("GET", "/api/v1/collection/default", false),
    ("POST", "/api/v1/collection/default/entry", false),
    ("DELETE", "/api/v1/collection/default/entry", false),
    ("GET", "/api/v1/collection/{id}", false),
    ("DELETE", "/api/v1/collection/{id}", false),
    ("POST", "/api/v1/collection/{id}/entry", false),
    ("DELETE", "/api/v1/collection/{id}/entry", false),
    ("GET", "/api/v1/object/{id}", true),
    ("POST", "/api/v1/object/{id}", false),
    ("DELETE", "/api/v1/object/{id}", false),
    ("GET", "/api/v1/screenshots", false),
    ("GET", "/api/v1/screenshots/{id}", false),
    ("DELETE", "/api/v1/screenshots/{id}", false),
    ("GET", "/api/v1/screenshots/game/{id}", false),
    ("POST", "/api/v1/screenshots/game/{id}", false),
    ("GET", "/api/v1/admin/game/{id}", false),
    ("PATCH", "/api/v1/admin/game/{id}", false),
    ("DELETE", "/api/v1/admin/game/{id}", false),
    ("PATCH", "/api/v1/admin/game/{id}/age-ratings", false),
    ("POST", "/api/v1/admin/game/{id}/metadata", false),
    ("PATCH", "/api/v1/admin/game/{id}/tags", false),
    ("GET", "/api/v1/admin/game/{id}/versions", false),
    ("PATCH", "/api/v1/admin/game/{id}/versions", false),
    ("DELETE", "/api/v1/admin/game/{id}/versions", false),
    ("POST", "/api/v1/admin/game/image", false),
    ("DELETE", "/api/v1/admin/game/image", false),
    ("GET", "/api/v1/admin/company", false),
    ("POST", "/api/v1/admin/company", false),
    ("GET", "/api/v1/admin/company/{id}", false),
    ("PATCH", "/api/v1/admin/company/{id}", false),
    ("DELETE", "/api/v1/admin/company/{id}", false),
    ("POST", "/api/v1/admin/company/{id}/banner", false),
    ("POST", "/api/v1/admin/company/{id}/icon", false),
    ("POST", "/api/v1/admin/company/{id}/game", false),
    ("PATCH", "/api/v1/admin/company/{id}/game", false),
    ("DELETE", "/api/v1/admin/company/{id}/game", false),
    ("GET", "/api/v1/admin/tags", false),
    ("POST", "/api/v1/admin/tags", false),
    ("DELETE", "/api/v1/admin/tags/{id}", false),
    ("GET", "/api/v1/admin/library", false),
    ("GET", "/api/v1/admin/library/libraries", false),
    ("GET", "/api/v1/admin/library/sources", false),
    ("POST", "/api/v1/admin/library/sources", false),
    ("PATCH", "/api/v1/admin/library/sources", false),
    ("DELETE", "/api/v1/admin/library/sources", false),
];

/// The routes that have a handler. Their behaviour is tested in `accounts_tests`, `events_tests`,
/// `invitations_tests` and `tasks_tests`.
const HANDLED: [(&str, &str); 26] = [
    ("GET", "/api/v1"),
    ("GET", "/api/v1/settings"),
    ("POST", "/api/v1/setup"),
    ("GET", "/api/v1/auth"),
    ("POST", "/api/v1/auth/signin/simple"),
    ("POST", "/api/v1/auth/signout"),
    ("GET", "/api/v1/user"),
    ("POST", "/api/v1/user/password"),
    ("GET", "/api/v1/admin/task"),
    ("POST", "/api/v1/admin/task"),
    ("GET", "/api/v1/admin/task/{id}"),
    ("GET", "/api/v1/events"),
    ("GET", "/api/v1/admin/auth"),
    ("GET", "/api/v1/admin/auth/invitation"),
    ("POST", "/api/v1/admin/auth/invitation"),
    ("DELETE", "/api/v1/admin/auth/invitation"),
    ("GET", "/api/v1/admin/users"),
    ("GET", "/api/v1/user/superlevel"),
    ("POST", "/api/v1/auth/link"),
    ("POST", "/api/v1/auth/link/account"),
    ("POST", "/api/v1/auth/link/password"),
    ("POST", "/api/v1/admin/users/{id}/password-link"),
    ("POST", "/api/v1/admin/users/{id}/disable"),
    ("POST", "/api/v1/admin/users/{id}/enable"),
    ("GET", "/api/v1/admin/users/{id}/purge-impact"),
    ("POST", "/api/v1/admin/users/{id}/purge"),
];

/// Method, path, response kind, success status, request body, request shape, query shape,
/// response shape.
type Expected = (
    &'static str,
    &'static str,
    &'static str,
    u16,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
);

#[test]
fn the_server_and_sign_in_routes_are_registered_with_their_contracts() {
    let expected: [Expected; 21] = [
        (
            "GET",
            "/api/v1",
            "json",
            200,
            "none",
            None,
            None,
            Some("ServerInfo"),
        ),
        (
            "GET",
            "/api/v1/settings",
            "json",
            200,
            "none",
            None,
            None,
            Some("ServerSettings"),
        ),
        (
            "POST",
            "/api/v1/setup",
            "empty",
            204,
            "json",
            Some("SetupRequest"),
            None,
            None,
        ),
        (
            "POST",
            "/api/v1/auth/signout",
            "empty",
            204,
            "none",
            None,
            None,
            None,
        ),
        (
            "GET",
            "/api/v1/auth",
            "json",
            200,
            "none",
            None,
            None,
            Some("AuthInfo"),
        ),
        (
            "GET",
            "/api/v1/auth/mfa",
            "json",
            200,
            "none",
            None,
            None,
            Some("MfaMethods"),
        ),
        (
            "POST",
            "/api/v1/auth/mfa/totp",
            "json",
            200,
            "json",
            Some("TotpRequest"),
            None,
            Some("EmptyObject"),
        ),
        (
            "POST",
            "/api/v1/auth/mfa/webauthn/start",
            "json",
            200,
            "none",
            None,
            None,
            Some("WebAuthnRequestOptions"),
        ),
        (
            "POST",
            "/api/v1/auth/mfa/webauthn/finish",
            "json",
            200,
            "json",
            Some("WebAuthnAssertion"),
            None,
            Some("EmptyObject"),
        ),
        (
            "GET",
            "/api/v1/auth/oidc/callback",
            "redirect",
            302,
            "none",
            None,
            Some("OidcCallbackQuery"),
            None,
        ),
        (
            "POST",
            "/api/v1/auth/oidc/logout",
            "json",
            200,
            "form",
            Some("OidcLogoutForm"),
            None,
            Some("OidcLogoutResponse"),
        ),
        (
            "POST",
            "/api/v1/auth/passkey/start",
            "json",
            200,
            "none",
            None,
            None,
            Some("WebAuthnRequestOptions"),
        ),
        (
            "POST",
            "/api/v1/auth/passkey/finish",
            "json",
            200,
            "json",
            Some("WebAuthnAssertion"),
            None,
            Some("EmptyObject"),
        ),
        (
            "POST",
            "/api/v1/auth/signin/simple",
            "json",
            200,
            "json",
            Some("SigninRequest"),
            None,
            Some("SigninResponse"),
        ),
        (
            "POST",
            "/api/v1/auth/link",
            "json",
            200,
            "json",
            Some("LinkRequest"),
            None,
            Some("LinkInfo"),
        ),
        (
            "POST",
            "/api/v1/auth/link/account",
            "empty",
            204,
            "json",
            Some("RegistrationRequest"),
            None,
            None,
        ),
        (
            "POST",
            "/api/v1/auth/link/password",
            "empty",
            204,
            "json",
            Some("LinkPasswordRequest"),
            None,
            None,
        ),
        (
            "GET",
            "/api/v1/admin/auth",
            "json",
            200,
            "none",
            None,
            None,
            Some("AdminAuthInfo"),
        ),
        (
            "GET",
            "/api/v1/admin/auth/invitation",
            "json",
            200,
            "none",
            None,
            None,
            Some("InvitationList"),
        ),
        (
            "POST",
            "/api/v1/admin/auth/invitation",
            "json",
            200,
            "json",
            Some("InvitationCreate"),
            None,
            Some("NewInvitation"),
        ),
        (
            "DELETE",
            "/api/v1/admin/auth/invitation",
            "json",
            200,
            "json",
            Some("InvitationDelete"),
            None,
            Some("EmptyObject"),
        ),
    ];
    let inventory = built().inventory();
    assert_eq!(inventory.len(), ROUTES.len());
    for (method, path, response, status, body, request, query, answer) in expected {
        let info = inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap_or_else(|| panic!("{method} {path} is not registered"));
        let contract = &info.contract;
        assert_eq!(contract.response().as_str(), response, "{method} {path}");
        assert_eq!(contract.success_statuses(), [status], "{method} {path}");
        assert_eq!(
            contract.request_body_kind().as_str(),
            body,
            "{method} {path}"
        );
        assert_eq!(contract.request_shape_name(), request, "{method} {path}");
        assert_eq!(contract.query_shape_name(), query, "{method} {path}");
        assert_eq!(contract.response_shape_name(), answer, "{method} {path}");
        let public = ROUTES
            .iter()
            .find(|(m, p, _)| *m == method && *p == path)
            .unwrap()
            .2;
        assert_eq!(
            info.policy.public_reason().is_some(),
            public,
            "{method} {path}"
        );
    }
}

#[test]
fn every_named_shape_is_an_exported_type() {
    let registry = built();
    let directory =
        std::env::temp_dir().join(format!("registry-named-shapes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    crate::route_export::export_shapes(&registry, &directory).unwrap();
    for info in registry.inventory() {
        for name in [
            info.contract.request_shape_name(),
            info.contract.query_shape_name(),
            info.contract.response_shape_name(),
        ]
        .into_iter()
        .flatten()
        {
            assert!(
                directory.join(format!("{name}.ts")).is_file(),
                "{} {}: {name}",
                info.method,
                info.path
            );
        }
    }
    for socket in registry.socket_inventory() {
        for root in socket.shape_roots() {
            let name = root.name();
            assert!(
                directory.join(format!("{name}.ts")).is_file(),
                "{}: {name}",
                socket.path.as_str()
            );
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn public_routes_answer_anonymous_callers_with_the_missing_implementation() {
    let router = router();
    for (method, path, public) in ROUTES.iter().filter(|route| route.2) {
        if HANDLED.contains(&(*method, *path)) {
            continue;
        }
        let reply = call(&router, method, path, None);
        assert_eq!(
            reply.status,
            StatusCode::NOT_IMPLEMENTED,
            "{method} {path} {public}"
        );
        assert_eq!(reply.code(), "not_implemented", "{method} {path}");
        assert!(reply.headers.get("set-cookie").is_none(), "{method} {path}");
    }
}

#[test]
fn protected_routes_ask_anonymous_callers_to_sign_in() {
    let router = router();
    for (method, path, _) in ROUTES.iter().filter(|route| !route.2) {
        let reply = call(&router, method, path, None);
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(reply.code(), "unauthenticated", "{method} {path}");
    }
}

#[test]
fn second_factor_routes_accept_only_a_pending_session() {
    let router = router();
    let steps = [
        ("GET", "/api/v1/auth/mfa"),
        ("POST", "/api/v1/auth/mfa/totp"),
        ("POST", "/api/v1/auth/mfa/webauthn/start"),
        ("POST", "/api/v1/auth/mfa/webauthn/finish"),
    ];
    for (method, path) in steps {
        let pending = call(&router, method, path, Some(cookie("pending")));
        assert_eq!(
            pending.status,
            StatusCode::NOT_IMPLEMENTED,
            "{method} {path}"
        );
        for finished in ["user", "admin"] {
            let reply = call(&router, method, path, Some(cookie(finished)));
            assert_eq!(
                reply.status,
                StatusCode::FORBIDDEN,
                "{method} {path} {finished}"
            );
            assert_eq!(reply.code(), "forbidden");
        }
        let by_token = call(&router, method, path, Some(bearer("tok-admin")));
        assert_eq!(by_token.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
}

#[test]
fn administration_of_sign_in_needs_the_admin_right() {
    let router = router();
    // Without a body the routes that need one refuse, but only after the policy.
    let paths = [
        ("GET", "/api/v1/admin/auth", 200, 200),
        ("GET", "/api/v1/admin/auth/invitation", 503, 503),
        ("POST", "/api/v1/admin/auth/invitation", 415, 403),
        ("DELETE", "/api/v1/admin/auth/invitation", 415, 415),
    ];
    for (method, path, admin, admin_token) in paths {
        for (who, credential, status) in [
            ("admin", cookie("admin"), admin),
            ("admin token", bearer("tok-admin"), admin_token),
            ("admin personal token", bearer("tok-catalog-personal"), 403),
            ("admin device", bearer("device-catalog-admin"), 403),
            ("user", cookie("user"), 403),
            ("pending admin", cookie("admin-pending"), 403),
        ] {
            let reply = call(&router, method, path, Some(credential));
            assert_eq!(reply.status.as_u16(), status, "{method} {path} {who}");
        }
    }
}

#[test]
fn admin_auth_policies_refuse_personal_tokens_and_devices_with_admin_manage() {
    use server_domain::policy::{Decision, SessionKind};

    let inventory = built().inventory();
    let principals = table();
    let right = Right::new("admin:manage").unwrap();
    for (method, path) in [
        ("GET", "/api/v1/admin/auth"),
        ("GET", "/api/v1/admin/auth/invitation"),
        ("POST", "/api/v1/admin/auth/invitation"),
        ("DELETE", "/api/v1/admin/auth/invitation"),
    ] {
        let policy = &inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap()
            .policy;
        let requirement = policy.requirement().unwrap();
        assert_eq!(requirement.rights(), &[right]);
        // Making an invitation needs a person who signed in a moment ago.
        let (kind, others) = if method == "POST" {
            (SessionKind::Interactive, Decision::Forbidden)
        } else {
            (SessionKind::Administration, Decision::Allow)
        };
        assert_eq!(requirement.session(), kind);
        for (credential, expected) in [
            ("admin", Decision::Allow),
            ("old-admin", others),
            ("tok-admin", others),
            ("tok-catalog-personal", Decision::Forbidden),
            ("device-catalog-admin", Decision::Forbidden),
        ] {
            let principal = principals.0.get(credential).unwrap();
            assert!(principal.rights().contains(right), "{credential}");
            assert_eq!(
                policy.decide(principal),
                expected,
                "{method} {path} {credential}"
            );
        }
    }
}

#[test]
fn settings_need_their_right() {
    // Without accounts the handler cannot answer, but it is reached.
    let router = router();
    for (who, credential, status) in [
        ("user", cookie("user"), 503),
        ("admin", cookie("admin"), 503),
        ("store window", cookie("store"), 503),
        ("service token with the right", bearer("tok-settings"), 403),
        (
            "personal token with the right",
            bearer("tok-catalog-personal"),
            503,
        ),
        ("device with the right", bearer("device-catalog-admin"), 503),
        ("token without the right", bearer("tok-emoji"), 403),
        ("pending", cookie("pending"), 403),
    ] {
        let reply = call(&router, "GET", "/api/v1/settings", Some(credential));
        assert_eq!(reply.status.as_u16(), status, "{who}");
    }
}

#[test]
fn state_changing_routes_need_the_origin_except_the_logout_notification() {
    let router = router();
    let exempt = "/api/v1/auth/oidc/logout";
    for (method, path, _) in ROUTES.iter().filter(|route| route.0 != "GET") {
        let reply = send(&router, method, path, &[]);
        if *path == exempt {
            assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "{path}");
        } else {
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
            assert_eq!(reply.code(), "csrf_rejected", "{method} {path}");
        }
    }
}

#[test]
fn only_routes_that_change_the_session_set_its_cookie() {
    let listed: BTreeSet<(&str, String)> = built()
        .inventory()
        .into_iter()
        .filter(|info| info.contract.session_cookie_is_set())
        .map(|info| (info.method, info.path))
        .collect();
    let expected: BTreeSet<(&str, String)> = [
        ("GET", "/api/v1/auth/oidc/callback"),
        ("POST", "/api/v1/auth/passkey/start"),
        ("POST", "/api/v1/auth/passkey/finish"),
        ("POST", "/api/v1/auth/signin/simple"),
        ("POST", "/api/v1/auth/signout"),
        ("POST", "/api/v1/setup"),
        ("POST", "/api/v1/user/password"),
    ]
    .into_iter()
    .map(|(method, path)| (method, path.to_owned()))
    .collect();
    assert_eq!(listed, expected);
}

#[test]
fn other_methods_get_the_method_error() {
    let router = router();
    for (path, method) in [
        ("/api/v1", "POST"),
        ("/api/v1/settings", "DELETE"),
        ("/api/v1/setup", "GET"),
        ("/api/v1/auth/signin/simple", "GET"),
        ("/api/v1/admin/auth", "POST"),
        ("/api/v1/auth/oidc/callback", "POST"),
    ] {
        let reply = call(&router, method, path, None);
        assert_eq!(
            reply.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path}"
        );
        assert_eq!(reply.code(), "method_not_allowed");
    }
}

#[test]
fn the_application_registry_keeps_the_entry_routes_next_to_the_new_ones() {
    let inventory = registry::application().inventory();
    let paths: BTreeSet<&str> = inventory.iter().map(|info| info.path.as_str()).collect();
    for path in [
        "/auth/oidc",
        "/auth/signout",
        "/auth/callback/oidc",
        "/api/v1",
        "/api/v1/auth/signin/simple",
    ] {
        assert!(paths.contains(path), "{path}");
    }
    assert_eq!(inventory.len(), 6 + ROUTES.len());
}

/// Method, path, response kind, success status, request body, request shape, response shape,
/// path parameters (name and type).
type AccountExpected = (
    &'static str,
    &'static str,
    &'static str,
    u16,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    &'static [(&'static str, &'static str)],
);

#[test]
fn the_account_token_and_user_administration_routes_are_registered_with_their_contracts() {
    let id_string: &[(&str, &str)] = &[("id", "string")];
    let id_uuid: &[(&str, &str)] = &[("id", "uuid")];
    let expected: [AccountExpected; 28] = [
        (
            "GET",
            "/api/v1/user",
            "json",
            200,
            "none",
            None,
            Some("CurrentUser"),
            &[],
        ),
        (
            "POST",
            "/api/v1/user/password",
            "empty",
            204,
            "json",
            Some("PasswordChangeRequest"),
            None,
            &[],
        ),
        (
            "GET",
            "/api/v1/user/{id}",
            "json",
            200,
            "none",
            None,
            Some("UserProfile"),
            id_string,
        ),
        (
            "GET",
            "/api/v1/user/auth",
            "json",
            200,
            "none",
            None,
            Some("UserAuth"),
            &[],
        ),
        (
            "GET",
            "/api/v1/user/client",
            "json",
            200,
            "none",
            None,
            Some("ClientList"),
            &[],
        ),
        (
            "DELETE",
            "/api/v1/user/client/{id}",
            "empty",
            204,
            "none",
            None,
            None,
            id_string,
        ),
        (
            "GET",
            "/api/v1/user/mfa",
            "json",
            200,
            "none",
            None,
            Some("MfaStatus"),
            &[],
        ),
        (
            "POST",
            "/api/v1/user/mfa/totp/start",
            "json",
            200,
            "none",
            None,
            Some("TotpSetup"),
            &[],
        ),
        (
            "POST",
            "/api/v1/user/mfa/totp/finish",
            "empty",
            204,
            "json",
            Some("TotpRequest"),
            None,
            &[],
        ),
        (
            "POST",
            "/api/v1/user/mfa/webauthn/start",
            "json",
            200,
            "json",
            Some("PasskeyName"),
            Some("WebAuthnCreationOptions"),
            &[],
        ),
        (
            "POST",
            "/api/v1/user/mfa/webauthn/finish",
            "empty",
            204,
            "json",
            Some("WebAuthnRegistration"),
            None,
            &[],
        ),
        (
            "DELETE",
            "/api/v1/user/mfa/webauthn",
            "empty",
            204,
            "json",
            Some("PasskeyDelete"),
            None,
            &[],
        ),
        (
            "GET",
            "/api/v1/user/superlevel",
            "json",
            200,
            "none",
            None,
            Some("SuperlevelStatus"),
            &[],
        ),
        (
            "GET",
            "/api/v1/user/token",
            "json",
            200,
            "none",
            None,
            Some("ApiTokenList"),
            &[],
        ),
        (
            "POST",
            "/api/v1/user/token",
            "json",
            200,
            "json",
            Some("TokenCreate"),
            Some("NewApiToken"),
            &[],
        ),
        (
            "DELETE",
            "/api/v1/user/token/{id}",
            "empty",
            204,
            "none",
            None,
            None,
            id_uuid,
        ),
        (
            "GET",
            "/api/v1/user/token/acls",
            "json",
            200,
            "none",
            None,
            Some("AclDescriptions"),
            &[],
        ),
        (
            "GET",
            "/api/v1/token",
            "json",
            200,
            "none",
            None,
            Some("GrantedAcls"),
            &[],
        ),
        (
            "GET",
            "/api/v1/admin/token",
            "json",
            200,
            "none",
            None,
            Some("ApiTokenList"),
            &[],
        ),
        (
            "POST",
            "/api/v1/admin/token",
            "json",
            200,
            "json",
            Some("TokenCreate"),
            Some("NewApiToken"),
            &[],
        ),
        (
            "DELETE",
            "/api/v1/admin/token/{id}",
            "empty",
            204,
            "none",
            None,
            None,
            id_uuid,
        ),
        (
            "GET",
            "/api/v1/admin/token/acls",
            "json",
            200,
            "none",
            None,
            Some("AclDescriptions"),
            &[],
        ),
        (
            "GET",
            "/api/v1/admin/users",
            "json",
            200,
            "none",
            None,
            Some("AdminUserList"),
            &[],
        ),
        (
            "POST",
            "/api/v1/admin/users/{id}/disable",
            "empty",
            204,
            "none",
            None,
            None,
            id_string,
        ),
        (
            "POST",
            "/api/v1/admin/users/{id}/enable",
            "empty",
            204,
            "none",
            None,
            None,
            id_string,
        ),
        (
            "GET",
            "/api/v1/admin/users/{id}/purge-impact",
            "json",
            200,
            "none",
            None,
            Some("PurgePreview"),
            id_string,
        ),
        (
            "POST",
            "/api/v1/admin/users/{id}/purge",
            "empty",
            204,
            "json",
            Some("PurgeConfirmation"),
            None,
            id_string,
        ),
        (
            "POST",
            "/api/v1/admin/users/{id}/password-link",
            "json",
            200,
            "none",
            None,
            Some("AccountLink"),
            id_string,
        ),
    ];
    let inventory = built().inventory();
    for (method, path, response, status, body, request, answer, params) in expected {
        let info = inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap_or_else(|| panic!("{method} {path} is not registered"));
        let contract = &info.contract;
        assert_eq!(contract.response().as_str(), response, "{method} {path}");
        assert_eq!(contract.success_statuses(), [status], "{method} {path}");
        assert_eq!(
            contract.request_body_kind().as_str(),
            body,
            "{method} {path}"
        );
        assert_eq!(contract.request_shape_name(), request, "{method} {path}");
        assert_eq!(contract.query_shape_name(), None, "{method} {path}");
        assert_eq!(contract.response_shape_name(), answer, "{method} {path}");
        let declared: Vec<(&str, &str)> = contract
            .path_params()
            .iter()
            .map(|param| (param.name, param.kind.as_str()))
            .collect();
        assert_eq!(declared, params, "{method} {path}");
        let public = ROUTES
            .iter()
            .find(|(m, p, _)| *m == method && *p == path)
            .unwrap()
            .2;
        assert_eq!(
            info.policy.public_reason().is_some(),
            public,
            "{method} {path}"
        );
    }
}

/// The status of each caller on each route: a credential and what the route answers.
fn assert_matrix(
    router: &Router,
    routes: &[(&str, &str)],
    callers: &[(&str, Option<&str>, bool, u16)],
) {
    for (method, path) in routes {
        for (who, credential, is_cookie, status) in callers {
            let credential = credential.map(|name| {
                if *is_cookie {
                    cookie(name)
                } else {
                    bearer(name)
                }
            });
            let reply = call(router, method, path, credential);
            assert_eq!(reply.status.as_u16(), *status, "{method} {path} {who}");
        }
    }
}

#[test]
fn overview_and_token_routes_of_the_account_are_for_a_finished_browser_session_only() {
    let router = router();
    let routes = [
        ("GET", "/api/v1/user/auth"),
        ("GET", "/api/v1/user/mfa"),
        ("GET", "/api/v1/user/token"),
        ("POST", "/api/v1/user/token"),
        ("DELETE", "/api/v1/user/token/{id}"),
        ("GET", "/api/v1/user/token/acls"),
    ];
    let callers = [
        ("user", Some("user"), true, 501),
        ("admin", Some("admin"), true, 501),
        ("old sign-in", Some("old"), true, 501),
        ("pending", Some("pending"), true, 403),
        ("store window", Some("store"), true, 403),
        ("admin token", Some("tok-admin"), false, 403),
        ("token with a right", Some("tok-profile"), false, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &routes, &callers);
}

#[test]
fn browser_pairing_routes_pin_the_query_body_answers_and_policy() {
    use crate::registry::Csrf;
    use server_domain::policy::{MfaLevel, SessionKind};

    let registry = built();
    let inventory = registry.inventory();
    let pairing: Vec<_> = inventory
        .iter()
        .filter(|entry| entry.path.starts_with("/api/v1/client/auth"))
        .collect();
    assert_eq!(pairing.len(), 4);
    for (entry, method, path, query, body, shape, kind, status) in [
        (
            pairing[0],
            "GET",
            "/api/v1/client/auth",
            Some(("id", "PairingClientId")),
            None,
            Some("PairingClient"),
            "json",
            200,
        ),
        (
            pairing[1],
            "POST",
            "/api/v1/client/auth/callback",
            None,
            Some("PairingClientId"),
            Some("PairingCallback"),
            "json",
            200,
        ),
        (
            pairing[2],
            "GET",
            "/api/v1/client/auth/code",
            Some(("code", "PairingCodeQuery")),
            None,
            None,
            "text",
            200,
        ),
        (
            pairing[3],
            "POST",
            "/api/v1/client/auth/code",
            None,
            Some("PairingClientId"),
            None,
            "empty",
            204,
        ),
    ] {
        assert_eq!((entry.method, entry.path.as_str()), (method, path));
        let requirement = entry.policy.requirement().unwrap();
        assert_eq!(requirement.session(), SessionKind::Interactive);
        assert_eq!(requirement.mfa(), MfaLevel::Completed);
        assert!(requirement.rights().is_empty());
        assert_eq!(
            entry.contract.query_shape_name(),
            query.map(|(_, shape)| shape)
        );
        let query_fields = entry.contract.query_params();
        if let Some((name, _)) = query {
            assert_eq!(query_fields.len(), 1);
            assert_eq!(query_fields[0].name, name);
            assert_eq!(query_fields[0].kind, registry::ParamType::String);
            assert_eq!(query_fields[0].codec, registry::QueryCodec::Scalar);
        } else {
            assert!(query_fields.is_empty());
        }
        assert_eq!(entry.contract.request_shape_name(), body);
        assert_eq!(entry.contract.response_shape_name(), shape);
        let answers = entry.contract.answers();
        assert_eq!(answers.len(), 1);
        assert_eq!(
            (answers[0].kind.as_str(), answers[0].status),
            (kind, status)
        );
        assert_eq!(
            entry.contract.csrf_mode(),
            if method == "POST" {
                Csrf::Required
            } else if path == PAIRING_CLAIM {
                Csrf::SameOriginGet
            } else {
                Csrf::NotApplicable
            }
        );
        assert!(entry.contract.is_no_store());
        assert!(!entry.contract.session_cookie_is_set());
    }
}

#[test]
fn pairing_claim_requires_same_origin_and_rejects_head() {
    let router = router();
    let path = "/api/v1/client/auth?id=pending-client";
    let site = |value: &str| ("sec-fetch-site", value.to_owned());
    for evidence in [
        vec![site("same-origin")],
        vec![origin()],
        vec![site("same-origin"), origin()],
    ] {
        let mut headers = vec![cookie("user")];
        headers.extend(evidence);
        let reply = send(&router, "GET", path, &headers);
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(reply.code(), "not_implemented");
    }
    for evidence in [
        vec![],
        vec![site("same-site")],
        vec![site("cross-site")],
        vec![site("none")],
        vec![site("same-origin"), site("same-origin")],
        vec![
            site("same-origin"),
            ("origin", "https://other.example.test".to_owned()),
        ],
        vec![site("cross-site"), origin()],
        vec![origin(), origin()],
    ] {
        let mut headers = vec![cookie("user")];
        headers.extend(evidence);
        let reply = send(&router, "GET", path, &headers);
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{headers:?}");
        assert_eq!(reply.code(), "csrf_rejected", "{headers:?}");
    }
    let reply = send(
        &router,
        "HEAD",
        path,
        &[cookie("user"), site("same-origin")],
    );
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply.headers["allow"], "GET");
    assert!(reply.body.is_empty());
}

#[test]
fn pairing_claim_accepts_plain_http_browser_intent_with_a_finished_session() {
    let router = router_at(Scheme::Http);
    let path = "/api/v1/client/auth?id=pending-client";
    let cookie = |value| {
        (
            "cookie",
            format!("{}={value}", crate::auth::PLAIN_COOKIE_NAME),
        )
    };
    let intent = |value: &str| {
        (
            registry::HeaderSpec::PairingIntent.as_str(),
            value.to_owned(),
        )
    };

    let finished = send(&router, "GET", path, &[cookie("user"), intent("claim")]);
    assert_eq!(finished.status, StatusCode::NOT_IMPLEMENTED);
    let pending = send(&router, "GET", path, &[cookie("pending"), intent("claim")]);
    assert_eq!(pending.code(), "forbidden");

    for evidence in [
        vec![],
        vec![intent("wrong")],
        vec![intent("claim"), intent("claim")],
        vec![intent("claim"), ("sec-fetch-site", "cross-site".to_owned())],
        vec![
            intent("claim"),
            ("origin", "http://other.example.test".to_owned()),
        ],
    ] {
        let mut headers = vec![cookie("user")];
        headers.extend(evidence);
        let refused = send(&router, "GET", path, &headers);
        assert_eq!(refused.code(), "csrf_rejected");
    }

    let preflight = send(
        &router,
        "OPTIONS",
        path,
        &[
            ("origin", "http://other.example.test".to_owned()),
            ("access-control-request-method", "GET".to_owned()),
            (
                "access-control-request-headers",
                "x-impluvium-pairing".to_owned(),
            ),
        ],
    );
    assert_eq!(preflight.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(
        !preflight
            .headers
            .contains_key("access-control-allow-origin")
    );
    let head = send(&router, "HEAD", path, &[cookie("user"), intent("claim")]);
    assert_eq!(head.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(head.headers["allow"], "GET");
}

#[test]
fn browser_pairing_rejects_pending_mfa_before_the_placeholder() {
    let router = router();
    for (method, path) in [
        ("GET", "/api/v1/client/auth?id=pending-client"),
        ("POST", "/api/v1/client/auth/callback"),
        ("GET", "/api/v1/client/auth/code?code=EXAMPLE"),
        ("POST", "/api/v1/client/auth/code"),
    ] {
        for (credential, status, code) in [
            (Some(cookie("user")), 501, "not_implemented"),
            (Some(cookie("admin")), 501, "not_implemented"),
            (Some(cookie("pending")), 403, "forbidden"),
            (Some(cookie("admin-pending")), 403, "forbidden"),
            (Some(cookie("store")), 403, "forbidden"),
            (Some(bearer("tok-admin")), 403, "forbidden"),
            (None, 401, "unauthenticated"),
        ] {
            let reply = call(&router, method, path, credential);
            assert_eq!(reply.status.as_u16(), status, "{method} {path} {code}");
            assert_eq!(reply.code(), code);
        }
        if method == "POST" {
            let reply = send(&router, method, path, &[cookie("user")]);
            assert_eq!(reply.code(), "csrf_rejected", "{method} {path}");
        }
    }
}

#[test]
fn websocket_upgrades_use_their_own_paths_and_policies() {
    let router = router();
    for (path, token, other_token, allow) in [
        (
            "/api/v1/admin/system-data/ws",
            "tok-system-data-listen",
            "tok-notifications-listen",
            "GET",
        ),
        (
            "/api/v1/notifications/ws",
            "tok-notifications-listen",
            "tok-system-data-listen",
            "DELETE, GET, HEAD",
        ),
    ] {
        for (mut headers, status) in [
            (vec![origin(), cookie("user")], 501),
            (vec![origin(), cookie("pending")], 403),
            (vec![origin()], 401),
            (vec![bearer(token)], 501),
            (vec![bearer(other_token)], 403),
            (vec![bearer("service-notifications-listen")], 403),
        ] {
            headers.extend(websocket_headers());
            let reply = send(&router, "GET", path, &headers);
            assert_eq!(reply.status.as_u16(), status, "{path}");
        }
        let mut cross_site = vec![cookie("user")];
        cross_site.extend(websocket_headers());
        let reply = send(&router, "GET", path, &cross_site);
        assert_eq!(reply.code(), "csrf_rejected", "{path}");
        for method in ["HEAD", "POST"] {
            if method == "HEAD" && path == "/api/v1/notifications/ws" {
                continue;
            }
            let reply = send(&router, method, path, &[]);
            assert_eq!(
                reply.status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
            assert_eq!(reply.headers["allow"], allow);
        }
    }
    let path = "/api/v1/notifications/ws";
    let delete = call(&router, "DELETE", path, Some(cookie("user")));
    assert_eq!(delete.code(), "not_implemented");
    let listen_only = call(
        &router,
        "DELETE",
        path,
        Some(bearer("tok-notifications-listen")),
    );
    assert_eq!(listen_only.code(), "forbidden");
    let cross_site = send(&router, "DELETE", path, &[cookie("user")]);
    assert_eq!(cross_site.code(), "csrf_rejected");
}

fn websocket_headers() -> [(&'static str, String); 2] {
    [
        ("upgrade", "WebSocket".to_owned()),
        ("connection", "keep-alive, UpGrAdE".to_owned()),
    ]
}

#[test]
fn notification_socket_and_by_id_reads_enforce_distinct_policies() {
    let router = router();
    let path = "/api/v1/notifications/ws";
    for (method, token, status) in [
        ("GET", "tok-notifications-read", StatusCode::NOT_IMPLEMENTED),
        (
            "HEAD",
            "tok-notifications-read",
            StatusCode::NOT_IMPLEMENTED,
        ),
        ("GET", "tok-notifications-listen", StatusCode::FORBIDDEN),
        ("HEAD", "tok-notifications-listen", StatusCode::FORBIDDEN),
    ] {
        let reply = send(&router, method, path, &[bearer(token)]);
        assert_eq!(reply.status, status, "{method} {token}");
        if method == "HEAD" {
            assert!(reply.body.is_empty());
        }
    }
    for header in websocket_headers() {
        let reply = send(
            &router,
            "GET",
            path,
            &[bearer("tok-notifications-read"), header],
        );
        assert_eq!(reply.code(), "not_implemented", "partial upgrade uses HTTP");
    }
    for (token, code) in [
        ("tok-notifications-read", "forbidden"),
        ("tok-notifications-listen", "not_implemented"),
    ] {
        let mut headers = vec![bearer(token)];
        headers.extend(websocket_headers());
        assert_eq!(send(&router, "GET", path, &headers).code(), code);
    }
}

#[test]
fn changing_a_second_factor_needs_a_recent_sign_in() {
    let router = router();
    let routes = [
        ("POST", "/api/v1/user/mfa/totp/start"),
        ("POST", "/api/v1/user/mfa/totp/finish"),
        ("POST", "/api/v1/user/mfa/webauthn/start"),
        ("POST", "/api/v1/user/mfa/webauthn/finish"),
        ("DELETE", "/api/v1/user/mfa/webauthn"),
    ];
    let callers = [
        ("recent user", Some("user"), true, 501),
        ("recent admin", Some("admin"), true, 501),
        ("old sign-in", Some("old"), true, 403),
        ("pending", Some("pending"), true, 403),
        ("store window", Some("store"), true, 403),
        ("admin token", Some("tok-admin"), false, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &routes, &callers);
}

#[test]
fn profiles_devices_and_the_store_window_follow_their_rights() {
    let router = router();
    // A profile is part of the store window; devices are not.
    let profile = [("GET", "/api/v1/user/{id}")];
    let callers = [
        ("user", Some("user"), true, 501),
        ("store window", Some("store"), true, 501),
        (
            "service token with the right",
            Some("tok-profile"),
            false,
            403,
        ),
        (
            "personal token with the right",
            Some("tok-catalog-personal"),
            false,
            501,
        ),
        (
            "device with the right",
            Some("device-catalog-admin"),
            false,
            501,
        ),
        ("token without the right", Some("tok-emoji"), false, 403),
        ("pending", Some("pending"), true, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &profile, &callers);
    let list = [("GET", "/api/v1/user/client")];
    let callers = [
        ("user", Some("user"), true, 501),
        ("admin", Some("admin"), true, 501),
        ("store window", Some("store"), true, 403),
        (
            "service token with the right",
            Some("tok-clients"),
            false,
            403,
        ),
        (
            "personal token with the right",
            Some("tok-catalog-personal"),
            false,
            501,
        ),
        (
            "device with the right",
            Some("device-catalog-admin"),
            false,
            501,
        ),
        ("token with the other right", Some("tok-revoke"), false, 403),
        ("pending", Some("pending"), true, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &list, &callers);
    let revoke = [("DELETE", "/api/v1/user/client/{id}")];
    let callers = [
        ("user", Some("user"), true, 501),
        ("store window", Some("store"), true, 403),
        (
            "service token with the right",
            Some("tok-revoke"),
            false,
            403,
        ),
        (
            "personal token with the right",
            Some("tok-catalog-personal"),
            false,
            501,
        ),
        (
            "device with the right",
            Some("device-catalog-admin"),
            false,
            501,
        ),
        (
            "token with the other right",
            Some("tok-clients"),
            false,
            403,
        ),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &revoke, &callers);
}

#[test]
fn the_granted_rights_are_public_for_every_credential() {
    let router = router();
    for credential in [
        None,
        Some(cookie("user")),
        Some(cookie("pending")),
        Some(bearer("tok-emoji")),
    ] {
        let reply = call(&router, "GET", "/api/v1/token", credential);
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
    }
}

#[test]
fn the_list_of_accounts_needs_the_scoped_system_right() {
    let (method, path) = ("GET", "/api/v1/admin/users");
    let inventory = built().inventory();
    let info = inventory
        .iter()
        .find(|info| info.method == method && info.path == path)
        .unwrap();
    let requirement = info.policy.requirement().unwrap();
    assert_eq!(requirement.rights(), [Right::new("user:read").unwrap()]);
    assert_eq!(requirement.session().as_str(), "administration");
    let callers = [
        ("admin", Some("admin"), true, 503),
        ("scoped system", Some("tok-user-read"), false, 503),
        ("other scope", Some("tok-user-delete"), false, 403),
        ("broad system", Some("tok-admin"), false, 403),
        ("personal admin", Some("tok-catalog-personal"), false, 403),
        ("device admin", Some("device-catalog-admin"), false, 403),
        ("user", Some("user"), true, 403),
        ("store window", Some("store"), true, 403),
        ("pending admin", Some("admin-pending"), true, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router(), &[(method, path)], &callers);
}

#[test]
fn administration_of_tokens_needs_the_admin_right_in_a_browser_session() {
    let router = router();
    let routes = [
        ("GET", "/api/v1/admin/token"),
        ("POST", "/api/v1/admin/token"),
        ("DELETE", "/api/v1/admin/token/{id}"),
        ("GET", "/api/v1/admin/token/acls"),
    ];
    let callers = [
        ("admin", Some("admin"), true, 501),
        // A token that holds the right cannot manage tokens.
        ("admin token", Some("tok-admin"), false, 403),
        ("user", Some("user"), true, 403),
        ("store window", Some("store"), true, 403),
        ("pending admin", Some("admin-pending"), true, 403),
        ("token without the right", Some("tok-settings"), false, 403),
        ("anonymous", None, true, 401),
    ];
    assert_matrix(&router, &routes, &callers);
}

#[test]
fn routes_with_secrets_or_the_account_of_the_caller_are_never_cached() {
    let flagged: BTreeSet<(&str, String)> = built()
        .inventory()
        .into_iter()
        .filter(|info| info.contract.is_no_store())
        .map(|info| (info.method, info.path))
        .collect();
    let expected: BTreeSet<(&str, String)> = [
        ("GET", PAIRING_CLAIM),
        ("POST", "/api/v1/client/auth/callback"),
        ("GET", "/api/v1/client/auth/code"),
        ("POST", "/api/v1/client/auth/code"),
        // Signing in and out, and whether the setup is still open.
        ("GET", "/api/v1/auth"),
        ("POST", "/api/v1/auth/signin/simple"),
        ("POST", "/api/v1/auth/signout"),
        ("POST", "/api/v1/setup"),
        ("POST", "/api/v1/user/password"),
        // Account notification answers, including empty mutations.
        ("GET", "/api/v1/notifications"),
        ("GET", "/api/v1/notifications/{id}"),
        ("DELETE", "/api/v1/notifications/{id}"),
        ("POST", "/api/v1/notifications/{id}/read"),
        ("POST", "/api/v1/notifications/clear"),
        ("POST", "/api/v1/notifications/readall"),
        // Remaining administration answers.
        ("GET", "/api/v1/admin"),
        ("GET", "/api/v1/admin/depot"),
        ("POST", "/api/v1/admin/depot"),
        ("POST", "/api/v1/admin/depot/upload"),
        ("GET", "/api/v1/admin/groups"),
        ("POST", "/api/v1/admin/groups"),
        ("GET", "/api/v1/admin/groups/{id}"),
        ("PATCH", "/api/v1/admin/groups/{id}"),
        ("DELETE", "/api/v1/admin/groups/{id}"),
        ("PATCH", "/api/v1/admin/groups/{id}/members"),
        ("PATCH", "/api/v1/admin/groups/{id}/ratings"),
        ("GET", "/api/v1/admin/home"),
        ("GET", "/api/v1/admin/import/game"),
        ("POST", "/api/v1/admin/import/game"),
        ("GET", "/api/v1/admin/import/game/search"),
        ("GET", "/api/v1/admin/import/massversion"),
        ("POST", "/api/v1/admin/import/massversion"),
        ("GET", "/api/v1/admin/import/version"),
        ("POST", "/api/v1/admin/import/version"),
        ("GET", "/api/v1/admin/import/version/preload"),
        ("GET", "/api/v1/admin/search/game"),
        ("GET", "/api/v1/admin/services"),
        ("GET", "/api/v1/admin/settings/dummy-data"),
        ("GET", "/api/v1/admin/task"),
        ("POST", "/api/v1/admin/task"),
        ("GET", "/api/v1/admin/task/{id}"),
        ("GET", "/api/v1/user"),
        ("GET", "/api/v1/token"),
        // Age-filtered catalog answers and account-owned library/screenshot answers.
        ("GET", "/api/v1/store"),
        ("GET", "/api/v1/store/featured"),
        ("GET", "/api/v1/games/{id}"),
        ("GET", "/api/v1/collection"),
        ("POST", "/api/v1/collection"),
        ("GET", "/api/v1/collection/default"),
        ("POST", "/api/v1/collection/default/entry"),
        ("DELETE", "/api/v1/collection/default/entry"),
        ("GET", "/api/v1/collection/{id}"),
        ("DELETE", "/api/v1/collection/{id}"),
        ("POST", "/api/v1/collection/{id}/entry"),
        ("DELETE", "/api/v1/collection/{id}/entry"),
        ("POST", "/api/v1/object/{id}"),
        ("DELETE", "/api/v1/object/{id}"),
        ("GET", "/api/v1/screenshots"),
        ("GET", "/api/v1/screenshots/{id}"),
        ("DELETE", "/api/v1/screenshots/{id}"),
        ("GET", "/api/v1/screenshots/game/{id}"),
        ("POST", "/api/v1/screenshots/game/{id}"),
        ("POST", "/api/v1/user/mfa/totp/start"),
        ("POST", "/api/v1/user/token"),
        ("POST", "/api/v1/admin/token"),
        ("GET", "/api/v1/admin/auth/invitation"),
        ("POST", "/api/v1/admin/auth/invitation"),
        ("DELETE", "/api/v1/admin/auth/invitation"),
        ("GET", "/api/v1/admin/users"),
        ("GET", "/api/v1/user/superlevel"),
        ("POST", "/api/v1/auth/link"),
        ("POST", "/api/v1/auth/link/account"),
        ("POST", "/api/v1/auth/link/password"),
        ("POST", "/api/v1/admin/users/{id}/password-link"),
        ("POST", "/api/v1/admin/users/{id}/disable"),
        ("POST", "/api/v1/admin/users/{id}/enable"),
        ("GET", "/api/v1/admin/users/{id}/purge-impact"),
        ("POST", "/api/v1/admin/users/{id}/purge"),
        // The routes that set the session cookie are forced by it.
        ("GET", "/api/v1/auth/oidc/callback"),
        ("POST", "/api/v1/auth/passkey/start"),
        ("POST", "/api/v1/auth/passkey/finish"),
        ("POST", "/api/v1/auth/signin/simple"),
        ("GET", "/api/v1/admin/game/{id}"),
        ("PATCH", "/api/v1/admin/game/{id}"),
        ("DELETE", "/api/v1/admin/game/{id}"),
        ("PATCH", "/api/v1/admin/game/{id}/age-ratings"),
        ("POST", "/api/v1/admin/game/{id}/metadata"),
        ("PATCH", "/api/v1/admin/game/{id}/tags"),
        ("GET", "/api/v1/admin/game/{id}/versions"),
        ("PATCH", "/api/v1/admin/game/{id}/versions"),
        ("DELETE", "/api/v1/admin/game/{id}/versions"),
        ("POST", "/api/v1/admin/game/image"),
        ("DELETE", "/api/v1/admin/game/image"),
        ("GET", "/api/v1/admin/company"),
        ("POST", "/api/v1/admin/company"),
        ("GET", "/api/v1/admin/company/{id}"),
        ("PATCH", "/api/v1/admin/company/{id}"),
        ("DELETE", "/api/v1/admin/company/{id}"),
        ("POST", "/api/v1/admin/company/{id}/banner"),
        ("POST", "/api/v1/admin/company/{id}/icon"),
        ("POST", "/api/v1/admin/company/{id}/game"),
        ("PATCH", "/api/v1/admin/company/{id}/game"),
        ("DELETE", "/api/v1/admin/company/{id}/game"),
        ("GET", "/api/v1/admin/library"),
        ("GET", "/api/v1/admin/library/libraries"),
        ("GET", "/api/v1/admin/library/sources"),
        ("POST", "/api/v1/admin/library/sources"),
        ("PATCH", "/api/v1/admin/library/sources"),
        ("DELETE", "/api/v1/admin/library/sources"),
    ]
    .into_iter()
    .map(|(method, path)| (method, path.to_owned()))
    .collect();
    assert_eq!(flagged, expected);
    // Only the answers of the missing handler and of the gate are seen here, and the error
    // renderer stamps `no-store` on both; the success answers are tested in the router tests.
    let router = router();
    for (method, path) in &expected {
        let allowed = call(&router, method, path, Some(cookie("admin")));
        assert!(
            allowed.status == StatusCode::NOT_IMPLEMENTED
                || HANDLED.contains(&(method, path.as_str())),
            "{method} {path}"
        );
        assert_eq!(cache_control(&allowed), Some("no-store"), "{method} {path}");
        if *method == "POST" || path == PAIRING_CLAIM {
            // Without same-origin evidence the gate rejects the request and keeps no-store.
            let rejected = send(&router, method, path, &[cookie("admin")]);
            assert_eq!(rejected.status, StatusCode::FORBIDDEN, "{method} {path}");
            assert_eq!(
                cache_control(&rejected),
                Some("no-store"),
                "{method} {path}"
            );
        }
        let is_public = ROUTES
            .iter()
            .any(|(m, p, public)| m == method && *p == path && *public);
        if !is_public {
            let anonymous = call(&router, method, path, None);
            assert_eq!(
                anonymous.status,
                StatusCode::UNAUTHORIZED,
                "{method} {path}"
            );
            assert_eq!(
                cache_control(&anonymous),
                Some("no-store"),
                "{method} {path}"
            );
        }
    }
}

#[test]
fn literal_account_paths_win_over_the_id_of_a_profile() {
    let router = router();
    // The store window may read a profile but not the overview that shares the position.
    for (path, status) in [
        ("/api/v1/user/mfa", 403),
        ("/api/v1/user/auth", 403),
        ("/api/v1/user/client", 403),
        ("/api/v1/user/superlevel", 403),
        ("/api/v1/user/token", 403),
        ("/api/v1/user/someone", 501),
    ] {
        let reply = call(&router, "GET", path, Some(cookie("store")));
        assert_eq!(reply.status.as_u16(), status, "{path}");
    }
}

#[test]
fn the_superlevel_check_answers_get_only() {
    let router = router();
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let reply = call(
            &router,
            method,
            "/api/v1/user/superlevel",
            Some(cookie("user")),
        );
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(reply.code(), "method_not_allowed");
    }
}
