// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The `routes --json` command: the inventory of the routes the server
//! actually serves. It needs neither a database nor key files.

use std::process::ExitCode;

use serde_json::{Value, json};
use server_domain::policy::Policy;
use server_http::registry::{self, Contract, Csrf, ParamSpec, Registry, RouteInfo};
use server_http::router::FallbackInfo;

/// Prints the inventory of the application registry.
pub(crate) fn run_json() -> ExitCode {
    println!("{}", render(&registry::application()));
    ExitCode::SUCCESS
}

/// Renders the inventory as pretty-printed JSON.
pub(crate) fn render(registry: &Registry) -> String {
    let routes: Vec<Value> = registry.inventory().iter().map(route_json).collect();
    let fallbacks: Vec<Value> = registry.fallbacks().iter().map(fallback_json).collect();
    let document = json!({ "routes": routes, "fallbacks": fallbacks });
    serde_json::to_string_pretty(&document).unwrap_or_default()
}

fn route_json(info: &RouteInfo) -> Value {
    json!({
        "method": info.method,
        "path": info.path,
        "policy": policy_json(&info.policy),
        "contract": contract_json(&info.contract),
    })
}

fn fallback_json(info: &FallbackInfo) -> Value {
    json!({ "kind": info.kind, "status": info.status, "policy": policy_json(&info.policy) })
}

fn policy_json(policy: &Policy) -> Value {
    match (policy.public_reason(), policy.requirement()) {
        (Some(reason), _) => json!({ "access": "public", "reason": reason }),
        (None, Some(requirement)) => {
            let mut value = json!({
                "access": "protected",
                "rights": requirement.rights().iter().map(|right| right.as_str()).collect::<Vec<_>>(),
                "session": requirement.session().as_str(),
                "mfa": requirement.mfa().as_str(),
                "fresh_login_within_secs": requirement.fresh_login_within_secs(),
            });
            if !requirement.any_rights().is_empty() {
                value["any_rights"] = json!(
                    requirement
                        .any_rights()
                        .iter()
                        .map(|right| right.as_str())
                        .collect::<Vec<_>>()
                );
            }
            value
        }
        (None, None) => json!({ "access": "denied" }),
    }
}

fn params_json(params: &[ParamSpec]) -> Vec<Value> {
    params
        .iter()
        .map(|param| json!({ "name": param.name, "type": param.kind.as_str() }))
        .collect()
}

fn contract_json(contract: &Contract) -> Value {
    let csrf = match contract.csrf_mode() {
        Csrf::Exempt(reason) => json!({ "mode": "exempt", "reason": reason }),
        other => json!({ "mode": other.as_str() }),
    };
    let limits = contract.limits();
    let mut value = json!({
        "path_params": params_json(contract.path_params()),
        "query_params": params_json(contract.query_params()),
        "request_body": contract.request_body_kind().as_str(),
        "response": contract.response().as_str(),
        "success_statuses": contract.success_statuses(),
        "csrf": csrf,
        "limits": {
            "max_body_bytes": limits.max_body_bytes,
            "timeout_ms": u64::try_from(limits.timeout.as_millis()).unwrap_or(u64::MAX),
        },
    });
    // The named shapes, the cookie and the cache rule are listed only where a contract
    // declares them.
    if let Some(object) = value.as_object_mut() {
        let shapes = [
            ("request_shape", contract.request_shape_name()),
            ("query_shape", contract.query_shape_name()),
            ("response_shape", contract.response_shape_name()),
        ];
        for (key, name) in shapes {
            if let Some(name) = name {
                object.insert(key.to_owned(), json!(name));
            }
        }
        if contract.session_cookie_is_set() {
            object.insert("sets_session_cookie".to_owned(), json!(true));
        }
        if contract.is_no_store() {
            object.insert("no_store".to_owned(), json!(true));
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use server_domain::policy::{MfaLevel, Requirement, Right, SessionKind};
    use server_http::registry::{BodyKind, Limits, ParamType, ResponseKind};

    use super::*;

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn templates_overlap(left: &str, right: &str) -> bool {
        let left: Vec<_> = left.split('/').collect();
        let right: Vec<_> = right.split('/').collect();
        left.len() == right.len()
            && left.iter().zip(&right).all(|(left, right)| {
                left == right || left.starts_with('{') || right.starts_with('{')
            })
    }

    #[test]
    fn template_overlap_checks_complete_segments_and_parameter_positions() {
        assert!(templates_overlap(
            "/api/v1/notifications/{id}",
            "/api/v1/notifications/ws"
        ));
        assert!(templates_overlap(
            "/api/v1/notifications/ws",
            "/api/v1/notifications/{id}"
        ));
        assert!(templates_overlap("/games/{id}", "/games/{game_id}"));
        assert!(!templates_overlap(
            "/api/v1/notifications/{id}",
            "/api/v1/notifications/ws/read"
        ));
        assert!(!templates_overlap(
            "/api/v1/object/{id}",
            "/api/v1/notifications/ws"
        ));
        assert!(!templates_overlap(
            "/api/v1/notifications/ws",
            "/api/v1/notifications/readall"
        ));
    }

    #[test]
    fn every_inherited_route_is_registered_or_explicitly_classified() {
        use std::collections::BTreeSet;

        use server_http::api_v1::classified::{Category, InheritedMethod, ROUTES};
        use server_http::registry::PathTemplate;

        let inherited: Value =
            serde_json::from_str(include_str!("../../../shared/api/generated/inventory.json"))
                .unwrap();
        let normalize = |path: &str| {
            path.split('/')
                .map(|segment| match segment.strip_prefix(':') {
                    Some(name) => format!("{{{name}}}"),
                    None => segment.to_owned(),
                })
                .collect::<Vec<_>>()
                .join("/")
        };
        let mut inventory = BTreeSet::new();
        let mut websocket_inventory = BTreeSet::new();
        for entry in inherited["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .chain(inherited["serverRoutes"].as_array().unwrap())
        {
            let method = entry["method"].as_str().unwrap().to_owned();
            let path = normalize(entry["path"].as_str().unwrap());
            assert!(
                inventory.insert((method.clone(), path.clone())),
                "duplicate inventory {method} {path}"
            );
            if entry["kind"] == "websocket" {
                websocket_inventory.insert((method, path));
            }
        }
        let application = registry::application().inventory();
        let registered: BTreeSet<_> = application
            .iter()
            .map(|entry| (entry.method.to_owned(), entry.path.clone()))
            .collect();
        let mut redirects = BTreeSet::new();
        for rule in inherited["redirectRules"].as_array().unwrap() {
            let path = normalize(rule["path"].as_str().unwrap());
            let target = normalize(rule["target"].as_str().unwrap());
            assert_eq!(rule["kind"], "redirect", "{path}");
            assert!(
                inventory.insert(("GET".to_owned(), path.clone())),
                "duplicate redirect GET {path}"
            );
            assert!(redirects.insert((path.clone(), target.clone())));
            let route = application
                .iter()
                .find(|entry| entry.method == "GET" && entry.path == path)
                .unwrap_or_else(|| panic!("missing redirect GET {path}"));
            assert_eq!(route.contract.response(), ResponseKind::Redirect, "{path}");
            assert!(
                registered.contains(&("GET".to_owned(), target.clone())),
                "missing redirect target GET {target} for {path}"
            );
        }
        assert_eq!(
            redirects,
            BTreeSet::from([(
                "/auth/callback/oidc".to_owned(),
                "/api/v1/auth/oidc/callback".to_owned(),
            )])
        );
        let mut classified = BTreeSet::new();
        let mut classified_websockets = BTreeSet::new();
        let mut actual_overlaps = BTreeSet::new();
        for entry in ROUTES {
            let key = (entry.method.as_str().to_owned(), entry.path.to_owned());
            PathTemplate::parse(entry.path).expect("the classified path is valid");
            assert!(
                !entry.reason.trim().is_empty(),
                "missing reason: {} {}",
                key.0,
                key.1
            );
            assert!(
                classified.insert(key.clone()),
                "duplicate classification: {} {}",
                key.0,
                key.1
            );
            assert!(
                inventory.contains(&key),
                "stale classification: {} {}",
                key.0,
                key.1
            );
            assert!(
                !registered.contains(&key),
                "registered and classified: {} {}",
                key.0,
                key.1
            );
            if entry.category == Category::WebSocket {
                classified_websockets.insert(key.clone());
            }
            if entry.category == Category::DesktopConnect {
                assert!(
                    entry.path.starts_with("/api/v1/client/"),
                    "desktop classification outside client API: {} {}",
                    key.0,
                    key.1
                );
            }
            for (method, template) in &registered {
                let method_matches = entry.method.as_str() == method.as_str()
                    || entry.method == InheritedMethod::Any
                    || (entry.method == InheritedMethod::Head && method == "GET");
                if method_matches
                    && template.contains('{')
                    && templates_overlap(template, entry.path)
                {
                    actual_overlaps.insert((
                        entry.method.as_str().to_owned(),
                        entry.path.to_owned(),
                        method.clone(),
                        template.clone(),
                    ));
                }
            }
            if entry.category == Category::RouterHead {
                assert!(
                    registered.contains(&("GET".to_owned(), entry.path.to_owned())),
                    "missing GET for HEAD {}",
                    entry.path
                );
            }
        }
        assert_eq!(classified_websockets, websocket_inventory);
        let mut explained_overlaps = BTreeSet::new();
        for (method, path, registered_method, template, reason) in [
            (
                "GET",
                "/api/v1/notifications/ws",
                "GET",
                "/api/v1/notifications/{id}",
                "Register the later WebSocket as a static path before the by-id route; unknown notification ids return 400, never a fallback.",
            ),
            (
                "*",
                "/api/v1/user/superlevel",
                "GET",
                "/api/v1/user/{id}",
                "The inherited wildcard is removed; the registered literal GET superlevel probe takes precedence over the profile id template, and other methods remain removed.",
            ),
            (
                "HEAD",
                "/api/v1/object/{id}",
                "GET",
                "/api/v1/object/{id}",
                "Axum already serves HEAD through the object's GET registration, suppressing the body.",
            ),
        ] {
            let key = (
                method.to_owned(),
                path.to_owned(),
                registered_method.to_owned(),
                template.to_owned(),
            );
            assert!(!reason.trim().is_empty(), "{method} {path}");
            assert!(
                actual_overlaps.contains(&key),
                "stale overlap explanation: {method} {path} with {registered_method} {template}"
            );
            assert!(
                explained_overlaps.insert(key),
                "duplicate overlap explanation: {method} {path}"
            );
        }
        for (method, path, registered_method, template) in actual_overlaps {
            assert!(
                explained_overlaps.contains(&(
                    method.clone(),
                    path.clone(),
                    registered_method.clone(),
                    template.clone(),
                )),
                "unexplained classified overlap: {method} {path} with {registered_method} {template}"
            );
        }
        for (method, path) in &inventory {
            let key = (method.clone(), path.clone());
            assert!(
                registered.contains(&key) || classified.contains(&key),
                "unexplained inherited route: {method} {path}"
            );
        }
        // The former method-independent handler was deliberately narrowed to the UI's GET.
        let new = [(
            "GET",
            "/api/v1/user/superlevel",
            "The inherited wildcard handler is replaced by the browser's GET-only probe.",
        )];
        for (method, path, reason) in new {
            let key = (method.to_owned(), path.to_owned());
            assert!(!reason.is_empty());
            assert!(
                registered.contains(&key),
                "new route is not registered: {method} {path}"
            );
            assert!(
                !inventory.contains(&key),
                "new route is inherited: {method} {path}"
            );
        }
        for (method, path) in &registered {
            if path == "/api/v1" || path.starts_with("/api/v1/") {
                assert!(
                    inventory.contains(&(method.clone(), path.clone()))
                        || new.iter().any(|(new_method, new_path, _)| {
                            *new_method == method.as_str() && *new_path == path.as_str()
                        }),
                    "unexplained new route: {method} {path}"
                );
            }
        }
        assert_eq!(inventory.len(), 182);
        assert_eq!(registered.len(), 141);
        assert_eq!(
            registered
                .iter()
                .filter(|(_, path)| path == "/api/v1" || path.starts_with("/api/v1/"))
                .count(),
            136
        );
        assert_eq!(inventory.intersection(&registered).count(), 138);
        assert_eq!(classified.len(), 44);
        for (category, count) in [
            (Category::WebSocket, 4),
            (Category::DesktopConnect, 34),
            (Category::BrowserPairing, 4),
            (Category::Removed, 1),
            (Category::RouterHead, 1),
        ] {
            assert_eq!(
                ROUTES
                    .iter()
                    .filter(|entry| entry.category == category)
                    .count(),
                count,
                "{category:?}"
            );
        }
        assert_eq!(new.len(), 1);
    }

    #[test]
    fn application_inventory_lists_only_what_is_served() {
        let document = parse(&render(&registry::application()));
        let served: Vec<(&str, &str)> = document["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["method"].as_str().unwrap(),
                    entry["path"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            served,
            [
                ("GET", "/api/health/live"),
                ("GET", "/api/health/ready"),
                ("GET", "/api/v1"),
                ("GET", "/api/v1/admin"),
                ("GET", "/api/v1/admin/auth"),
                ("GET", "/api/v1/admin/auth/invitation"),
                ("POST", "/api/v1/admin/auth/invitation"),
                ("DELETE", "/api/v1/admin/auth/invitation"),
                ("GET", "/api/v1/admin/company"),
                ("POST", "/api/v1/admin/company"),
                ("GET", "/api/v1/admin/company/{id}"),
                ("PATCH", "/api/v1/admin/company/{id}"),
                ("DELETE", "/api/v1/admin/company/{id}"),
                ("POST", "/api/v1/admin/company/{id}/banner"),
                ("POST", "/api/v1/admin/company/{id}/game"),
                ("PATCH", "/api/v1/admin/company/{id}/game"),
                ("DELETE", "/api/v1/admin/company/{id}/game"),
                ("POST", "/api/v1/admin/company/{id}/icon"),
                ("GET", "/api/v1/admin/depot"),
                ("POST", "/api/v1/admin/depot"),
                ("POST", "/api/v1/admin/depot/upload"),
                ("POST", "/api/v1/admin/game/image"),
                ("DELETE", "/api/v1/admin/game/image"),
                ("GET", "/api/v1/admin/game/{id}"),
                ("PATCH", "/api/v1/admin/game/{id}"),
                ("DELETE", "/api/v1/admin/game/{id}"),
                ("PATCH", "/api/v1/admin/game/{id}/age-ratings"),
                ("POST", "/api/v1/admin/game/{id}/metadata"),
                ("PATCH", "/api/v1/admin/game/{id}/tags"),
                ("GET", "/api/v1/admin/game/{id}/versions"),
                ("PATCH", "/api/v1/admin/game/{id}/versions"),
                ("DELETE", "/api/v1/admin/game/{id}/versions"),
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
                ("GET", "/api/v1/admin/library"),
                ("GET", "/api/v1/admin/library/libraries"),
                ("GET", "/api/v1/admin/library/sources"),
                ("POST", "/api/v1/admin/library/sources"),
                ("PATCH", "/api/v1/admin/library/sources"),
                ("DELETE", "/api/v1/admin/library/sources"),
                ("GET", "/api/v1/admin/news"),
                ("POST", "/api/v1/admin/news"),
                ("GET", "/api/v1/admin/news/{id}"),
                ("DELETE", "/api/v1/admin/news/{id}"),
                ("GET", "/api/v1/admin/search/game"),
                ("GET", "/api/v1/admin/services"),
                ("PATCH", "/api/v1/admin/settings"),
                ("GET", "/api/v1/admin/settings/dummy-data"),
                ("POST", "/api/v1/admin/settings/logo"),
                ("GET", "/api/v1/admin/tags"),
                ("POST", "/api/v1/admin/tags"),
                ("DELETE", "/api/v1/admin/tags/{id}"),
                ("GET", "/api/v1/admin/task"),
                ("POST", "/api/v1/admin/task"),
                ("GET", "/api/v1/admin/token"),
                ("POST", "/api/v1/admin/token"),
                ("GET", "/api/v1/admin/token/acls"),
                ("DELETE", "/api/v1/admin/token/{id}"),
                ("GET", "/api/v1/admin/users"),
                ("GET", "/api/v1/admin/users/{id}"),
                ("DELETE", "/api/v1/admin/users/{id}"),
                ("GET", "/api/v1/auth"),
                ("GET", "/api/v1/auth/mfa"),
                ("POST", "/api/v1/auth/mfa/totp"),
                ("POST", "/api/v1/auth/mfa/webauthn/finish"),
                ("POST", "/api/v1/auth/mfa/webauthn/start"),
                ("GET", "/api/v1/auth/oidc/callback"),
                ("POST", "/api/v1/auth/oidc/logout"),
                ("POST", "/api/v1/auth/passkey/finish"),
                ("POST", "/api/v1/auth/passkey/start"),
                ("POST", "/api/v1/auth/signin/simple"),
                ("GET", "/api/v1/auth/signup/simple"),
                ("POST", "/api/v1/auth/signup/simple"),
                ("GET", "/api/v1/collection"),
                ("POST", "/api/v1/collection"),
                ("GET", "/api/v1/collection/default"),
                ("POST", "/api/v1/collection/default/entry"),
                ("DELETE", "/api/v1/collection/default/entry"),
                ("GET", "/api/v1/collection/{id}"),
                ("DELETE", "/api/v1/collection/{id}"),
                ("POST", "/api/v1/collection/{id}/entry"),
                ("DELETE", "/api/v1/collection/{id}/entry"),
                ("GET", "/api/v1/companies/{id}"),
                ("GET", "/api/v1/emoji/{codepoint}"),
                ("GET", "/api/v1/games/{id}"),
                ("GET", "/api/v1/news"),
                ("GET", "/api/v1/news/{id}"),
                ("GET", "/api/v1/notifications"),
                ("POST", "/api/v1/notifications/clear"),
                ("POST", "/api/v1/notifications/readall"),
                ("GET", "/api/v1/notifications/{id}"),
                ("DELETE", "/api/v1/notifications/{id}"),
                ("POST", "/api/v1/notifications/{id}/read"),
                ("GET", "/api/v1/object/{id}"),
                ("POST", "/api/v1/object/{id}"),
                ("DELETE", "/api/v1/object/{id}"),
                ("GET", "/api/v1/screenshots"),
                ("GET", "/api/v1/screenshots/game/{id}"),
                ("POST", "/api/v1/screenshots/game/{id}"),
                ("GET", "/api/v1/screenshots/{id}"),
                ("DELETE", "/api/v1/screenshots/{id}"),
                ("GET", "/api/v1/settings"),
                ("POST", "/api/v1/setup"),
                ("GET", "/api/v1/store"),
                ("GET", "/api/v1/store/featured"),
                ("GET", "/api/v1/store/tags"),
                ("GET", "/api/v1/tags/{id}"),
                ("GET", "/api/v1/token"),
                ("GET", "/api/v1/user"),
                ("GET", "/api/v1/user/auth"),
                ("GET", "/api/v1/user/client"),
                ("DELETE", "/api/v1/user/client/{id}"),
                ("GET", "/api/v1/user/mfa"),
                ("POST", "/api/v1/user/mfa/totp/finish"),
                ("POST", "/api/v1/user/mfa/totp/start"),
                ("DELETE", "/api/v1/user/mfa/webauthn"),
                ("POST", "/api/v1/user/mfa/webauthn/finish"),
                ("POST", "/api/v1/user/mfa/webauthn/start"),
                ("GET", "/api/v1/user/superlevel"),
                ("GET", "/api/v1/user/token"),
                ("POST", "/api/v1/user/token"),
                ("GET", "/api/v1/user/token/acls"),
                ("DELETE", "/api/v1/user/token/{id}"),
                ("GET", "/api/v1/user/{id}"),
                ("GET", "/auth/callback/oidc"),
                ("GET", "/auth/oidc"),
                ("GET", "/auth/signout"),
            ]
        );
        let protected: Vec<&str> = document["routes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["policy"]["access"] == "protected")
            .map(|entry| entry["path"].as_str().unwrap())
            .collect();
        assert_eq!(
            protected,
            [
                "/api/v1/admin/auth",
                "/api/v1/admin/auth/invitation",
                "/api/v1/admin/auth/invitation",
                "/api/v1/admin/auth/invitation",
                "/api/v1/admin/company",
                "/api/v1/admin/company",
                "/api/v1/admin/company/{id}",
                "/api/v1/admin/company/{id}",
                "/api/v1/admin/company/{id}",
                "/api/v1/admin/company/{id}/banner",
                "/api/v1/admin/company/{id}/game",
                "/api/v1/admin/company/{id}/game",
                "/api/v1/admin/company/{id}/game",
                "/api/v1/admin/company/{id}/icon",
                "/api/v1/admin/depot",
                "/api/v1/admin/depot",
                "/api/v1/admin/depot/upload",
                "/api/v1/admin/game/image",
                "/api/v1/admin/game/image",
                "/api/v1/admin/game/{id}",
                "/api/v1/admin/game/{id}",
                "/api/v1/admin/game/{id}",
                "/api/v1/admin/game/{id}/age-ratings",
                "/api/v1/admin/game/{id}/metadata",
                "/api/v1/admin/game/{id}/tags",
                "/api/v1/admin/game/{id}/versions",
                "/api/v1/admin/game/{id}/versions",
                "/api/v1/admin/game/{id}/versions",
                "/api/v1/admin/groups",
                "/api/v1/admin/groups",
                "/api/v1/admin/groups/{id}",
                "/api/v1/admin/groups/{id}",
                "/api/v1/admin/groups/{id}",
                "/api/v1/admin/groups/{id}/members",
                "/api/v1/admin/groups/{id}/ratings",
                "/api/v1/admin/home",
                "/api/v1/admin/import/game",
                "/api/v1/admin/import/game",
                "/api/v1/admin/import/game/search",
                "/api/v1/admin/import/massversion",
                "/api/v1/admin/import/massversion",
                "/api/v1/admin/import/version",
                "/api/v1/admin/import/version",
                "/api/v1/admin/import/version/preload",
                "/api/v1/admin/library",
                "/api/v1/admin/library/libraries",
                "/api/v1/admin/library/sources",
                "/api/v1/admin/library/sources",
                "/api/v1/admin/library/sources",
                "/api/v1/admin/library/sources",
                "/api/v1/admin/news",
                "/api/v1/admin/news",
                "/api/v1/admin/news/{id}",
                "/api/v1/admin/news/{id}",
                "/api/v1/admin/search/game",
                "/api/v1/admin/services",
                "/api/v1/admin/settings",
                "/api/v1/admin/settings/dummy-data",
                "/api/v1/admin/settings/logo",
                "/api/v1/admin/tags",
                "/api/v1/admin/tags",
                "/api/v1/admin/tags/{id}",
                "/api/v1/admin/task",
                "/api/v1/admin/task",
                "/api/v1/admin/token",
                "/api/v1/admin/token",
                "/api/v1/admin/token/acls",
                "/api/v1/admin/token/{id}",
                "/api/v1/admin/users",
                "/api/v1/admin/users/{id}",
                "/api/v1/admin/users/{id}",
                "/api/v1/auth/mfa",
                "/api/v1/auth/mfa/totp",
                "/api/v1/auth/mfa/webauthn/finish",
                "/api/v1/auth/mfa/webauthn/start",
                "/api/v1/collection",
                "/api/v1/collection",
                "/api/v1/collection/default",
                "/api/v1/collection/default/entry",
                "/api/v1/collection/default/entry",
                "/api/v1/collection/{id}",
                "/api/v1/collection/{id}",
                "/api/v1/collection/{id}/entry",
                "/api/v1/collection/{id}/entry",
                "/api/v1/companies/{id}",
                "/api/v1/emoji/{codepoint}",
                "/api/v1/games/{id}",
                "/api/v1/news",
                "/api/v1/news/{id}",
                "/api/v1/notifications",
                "/api/v1/notifications/clear",
                "/api/v1/notifications/readall",
                "/api/v1/notifications/{id}",
                "/api/v1/notifications/{id}",
                "/api/v1/notifications/{id}/read",
                "/api/v1/object/{id}",
                "/api/v1/object/{id}",
                "/api/v1/screenshots",
                "/api/v1/screenshots/game/{id}",
                "/api/v1/screenshots/game/{id}",
                "/api/v1/screenshots/{id}",
                "/api/v1/screenshots/{id}",
                "/api/v1/settings",
                "/api/v1/setup",
                "/api/v1/store",
                "/api/v1/store/featured",
                "/api/v1/store/tags",
                "/api/v1/tags/{id}",
                "/api/v1/user/auth",
                "/api/v1/user/client",
                "/api/v1/user/client/{id}",
                "/api/v1/user/mfa",
                "/api/v1/user/mfa/totp/finish",
                "/api/v1/user/mfa/totp/start",
                "/api/v1/user/mfa/webauthn",
                "/api/v1/user/mfa/webauthn/finish",
                "/api/v1/user/mfa/webauthn/start",
                "/api/v1/user/superlevel",
                "/api/v1/user/token",
                "/api/v1/user/token",
                "/api/v1/user/token/acls",
                "/api/v1/user/token/{id}",
                "/api/v1/user/{id}",
            ]
        );
        let fallbacks = document["fallbacks"].as_array().unwrap();
        let kinds: Vec<&str> = fallbacks
            .iter()
            .map(|entry| entry["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["unknown_path", "method_not_allowed"]);
        assert!(
            fallbacks
                .iter()
                .all(|entry| entry["policy"]["access"] == "public")
        );
    }

    #[test]
    fn route_entry_carries_policy_contract_and_limits() {
        let requirement = Requirement::authenticated()
            .require_rights(&[Right::new("emoji:read").unwrap()])
            .unwrap()
            .require_session(SessionKind::Interactive)
            .require_mfa(MfaLevel::Completed)
            .require_fresh_login_within(300)
            .unwrap();
        let contract = Contract::new(
            ResponseKind::Json,
            &[200, 201],
            Limits::new(4096, Duration::from_millis(2500)),
        )
        .path_param("id", ParamType::Uuid)
        .query_param("limit", ParamType::Integer)
        .request_body(BodyKind::Json)
        .csrf(Csrf::Required);
        let info = RouteInfo {
            method: "POST",
            path: "/api/v1/things/{id}".into(),
            policy: Policy::protected(requirement),
            contract,
        };
        assert_eq!(
            route_json(&info),
            json!({
                "method": "POST",
                "path": "/api/v1/things/{id}",
                "policy": {
                    "access": "protected",
                    "rights": ["emoji:read"],
                    "session": "interactive",
                    "mfa": "completed",
                    "fresh_login_within_secs": 300,
                },
                "contract": {
                    "path_params": [{ "name": "id", "type": "uuid" }],
                    "query_params": [{ "name": "limit", "type": "integer" }],
                    "request_body": "json",
                    "response": "json",
                    "success_statuses": [200, 201],
                    "csrf": { "mode": "required" },
                    "limits": { "max_body_bytes": 4096, "timeout_ms": 2500 },
                },
            })
        );
    }

    #[test]
    fn named_shapes_the_session_cookie_and_the_cache_rule_are_listed_only_where_declared() {
        let contract = Contract::new(
            ResponseKind::Json,
            &[200],
            Limits::new(4096, Duration::from_secs(1)),
        )
        .request_body(BodyKind::Json)
        .csrf(Csrf::Required)
        .request_shape::<server_http::api_types::contracts::auth::SigninRequest>()
        .query_shape::<server_http::api_types::contracts::auth::SignupQuery>()
        .response_shape::<server_http::api_types::contracts::auth::SigninResponse>()
        .sets_session_cookie()
        .no_store();
        let entry = contract_json(&contract);
        assert_eq!(entry["request_shape"], "SigninRequest");
        assert_eq!(entry["query_shape"], "SignupQuery");
        assert_eq!(entry["response_shape"], "SigninResponse");
        assert_eq!(entry["sets_session_cookie"], true);
        assert_eq!(entry["no_store"], true);
        let plain = contract_json(&Contract::new(
            ResponseKind::Json,
            &[200],
            Limits::new(0, Duration::from_secs(1)),
        ));
        for key in [
            "request_shape",
            "query_shape",
            "response_shape",
            "sets_session_cookie",
            "no_store",
        ] {
            assert!(plain.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn public_route_entry_shows_its_reason() {
        let info = RouteInfo {
            method: "GET",
            path: "/api/v1/ping".into(),
            policy: Policy::public("probe").unwrap(),
            contract: Contract::new(
                ResponseKind::Empty,
                &[204],
                Limits::new(0, Duration::from_secs(1)),
            ),
        };
        let entry = route_json(&info);
        assert_eq!(
            entry["policy"],
            json!({ "access": "public", "reason": "probe" })
        );
        assert_eq!(
            entry["contract"]["csrf"],
            json!({ "mode": "not_applicable" })
        );
    }
    #[test]
    fn binary_and_upload_inventory_names_keep_their_limits_and_shapes() {
        let document = parse(&render(&registry::application()));
        let routes = document["routes"].as_array().unwrap();
        let get = routes
            .iter()
            .find(|entry| entry["method"] == "GET" && entry["path"] == "/api/v1/object/{id}")
            .unwrap();
        assert_eq!(get["contract"]["response"], "binary-or-empty");
        assert_eq!(get["contract"]["response_shape"], "ObjectDownload");
        assert_eq!(get["contract"]["success_statuses"], json!([200, 304]));
        assert!(get["contract"].get("no_store").is_none());
        for path in ["/api/v1/object/{id}", "/api/v1/screenshots/game/{id}"] {
            let upload = routes
                .iter()
                .find(|entry| entry["method"] == "POST" && entry["path"] == path)
                .unwrap();
            assert_eq!(upload["contract"]["request_body"], "binary");
            assert_eq!(upload["contract"]["request_shape"], "BinaryUpload");
            assert_eq!(upload["contract"]["csrf"]["mode"], "required");
            assert_eq!(
                upload["contract"]["limits"]["max_body_bytes"],
                32 * 1024 * 1024
            );
            assert_eq!(upload["contract"]["no_store"], true);
        }
    }
    #[test]
    fn admin_multipart_inventory_and_alternative_system_rights_are_explicit() {
        let document = parse(&render(&registry::application()));
        let routes = document["routes"].as_array().unwrap();
        for path in [
            "/api/v1/admin/game/image",
            "/api/v1/admin/game/{id}/metadata",
            "/api/v1/admin/company/{id}/banner",
            "/api/v1/admin/company/{id}/icon",
            "/api/v1/admin/settings/logo",
        ] {
            let entry = routes
                .iter()
                .find(|entry| entry["method"] == "POST" && entry["path"] == path)
                .unwrap();
            assert_eq!(entry["contract"]["request_body"], "multipart");
            assert_eq!(
                entry["contract"]["limits"]["max_body_bytes"],
                32 * 1024 * 1024
            );
            assert_eq!(entry["contract"]["csrf"]["mode"], "required");
            assert_eq!(entry["policy"]["session"], "administration");
            assert!(entry["contract"]["request_shape"].is_string());
        }
        let game = routes
            .iter()
            .find(|entry| entry["method"] == "GET" && entry["path"] == "/api/v1/admin/game/{id}")
            .unwrap();
        assert_eq!(game["policy"]["rights"], json!(["game:read"]));
        assert!(game["policy"].get("any_rights").is_none());
        let patch = routes
            .iter()
            .find(|entry| entry["method"] == "PATCH" && entry["path"] == "/api/v1/admin/game/{id}")
            .unwrap();
        assert_eq!(patch["contract"]["limits"]["max_body_bytes"], 1024 * 1024);
        let source = routes
            .iter()
            .find(|entry| {
                entry["method"] == "GET" && entry["path"] == "/api/v1/admin/library/sources"
            })
            .unwrap();
        assert_eq!(source["policy"]["rights"], json!([]));
        assert_eq!(
            source["policy"]["any_rights"],
            json!(["library:sources:read", "setup:run"])
        );
    }

    #[test]
    fn remaining_admin_inventory_preserves_json_manifests_members_and_probe_policy() {
        let document = parse(&render(&registry::application()));
        let routes = document["routes"].as_array().unwrap();
        let entry = |method: &str, path: &str| {
            routes
                .iter()
                .find(|entry| entry["method"] == method && entry["path"] == path)
                .unwrap()
        };
        let upload = entry("POST", "/api/v1/admin/depot/upload");
        assert_eq!(upload["contract"]["request_body"], "json");
        assert_eq!(upload["contract"]["request_shape"], "AdminDepotUpload");
        assert_eq!(
            upload["contract"]["limits"]["max_body_bytes"],
            32 * 1024 * 1024
        );
        assert_eq!(upload["contract"]["csrf"]["mode"], "required");
        assert_eq!(upload["contract"]["no_store"], true);
        let members = entry("PATCH", "/api/v1/admin/groups/{id}/members");
        assert_eq!(members["contract"]["response"], "json-or-empty");
        assert_eq!(members["contract"]["success_statuses"], json!([200, 204]));
        assert_eq!(members["policy"]["rights"], json!(["user:delete"]));
        for (method, path) in [
            ("PATCH", "/api/v1/admin/groups/{id}/members"),
            ("POST", "/api/v1/admin/import/massversion"),
        ] {
            assert_eq!(
                entry(method, path)["contract"]["limits"]["max_body_bytes"],
                1024 * 1024
            );
        }
        for (method, path, right) in [
            ("GET", "/api/v1/admin/users", "user:read"),
            ("GET", "/api/v1/admin/users/{id}", "user:read"),
            ("DELETE", "/api/v1/admin/users/{id}", "user:delete"),
        ] {
            let policy = &entry(method, path)["policy"];
            assert_eq!(policy["rights"], json!([right]));
            assert_eq!(policy["session"], "administration");
        }
        for (method, path) in [
            ("GET", "/api/v1/store"),
            ("GET", "/api/v1/collection"),
            ("POST", "/api/v1/object/{id}"),
            ("GET", "/api/v1/screenshots"),
        ] {
            assert_eq!(entry(method, path)["policy"]["session"], "account");
        }
        assert_eq!(entry("GET", "/api/v1/admin")["policy"]["access"], "public");
        let search = entry("GET", "/api/v1/admin/search/game");
        assert_eq!(
            search["policy"]["any_rights"],
            json!(["depot:read", "game:read"])
        );
        assert_eq!(search["policy"]["rights"], json!([]));
        assert_eq!(
            entry("GET", "/api/v1/admin/settings/dummy-data")["policy"]["session"],
            "account"
        );
    }
}
