// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::registry::{Csrf, ParamType};
use server_domain::policy::{Decision, SessionKind};
use server_domain::principal::Device;

/// Method, path, right, response shape, request shape and request body.
type ExpectedNews = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    &'static str,
);

const NEWS_ROUTES: [ExpectedNews; 12] = [
    (
        "GET",
        "/api/v1/news",
        "news:read",
        Some("NewsList"),
        None,
        "none",
    ),
    (
        "GET",
        "/api/v1/news/{id}",
        "news:read",
        Some("NewsArticle"),
        None,
        "none",
    ),
    (
        "GET",
        "/api/v1/notifications",
        "notifications:read",
        Some("NotificationList"),
        None,
        "none",
    ),
    (
        "GET",
        "/api/v1/notifications/{id}",
        "notifications:read",
        Some("Notification"),
        None,
        "none",
    ),
    (
        "DELETE",
        "/api/v1/notifications/{id}",
        "notifications:delete",
        Some("EmptyObject"),
        None,
        "none",
    ),
    (
        "POST",
        "/api/v1/notifications/{id}/read",
        "notifications:mark",
        Some("Notification"),
        None,
        "none",
    ),
    (
        "POST",
        "/api/v1/notifications/clear",
        "notifications:mark",
        None,
        None,
        "none",
    ),
    (
        "POST",
        "/api/v1/notifications/readall",
        "notifications:mark",
        None,
        None,
        "none",
    ),
    (
        "GET",
        "/api/v1/admin/news",
        "news:read",
        Some("NewsList"),
        None,
        "none",
    ),
    (
        "POST",
        "/api/v1/admin/news",
        "news:create",
        Some("NewsArticle"),
        Some("NewsCreateForm"),
        "multipart",
    ),
    (
        "GET",
        "/api/v1/admin/news/{id}",
        "news:read",
        Some("NewsArticle"),
        None,
        "none",
    ),
    (
        "DELETE",
        "/api/v1/admin/news/{id}",
        "news:delete",
        Some("NewsDeleted"),
        None,
        "none",
    ),
];

#[test]
fn news_and_notification_contracts_register_every_declared_key() {
    let inventory = built().inventory();
    for (method, path, right, response, request, body) in NEWS_ROUTES {
        let info = inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap();
        let contract = &info.contract;
        let requirement = info.policy.requirement().unwrap();
        assert_eq!(requirement.rights(), &[Right::new(right).unwrap()]);
        assert!(requirement.any_rights().is_empty());
        assert_eq!(
            requirement.session(),
            if path.starts_with("/api/v1/admin/") {
                SessionKind::Administration
            } else {
                SessionKind::Account
            }
        );
        assert_eq!(requirement.mfa().as_str(), "not_required");
        assert_eq!(requirement.fresh_login_within_secs(), None);
        assert_eq!(contract.request_shape_name(), request);
        assert_eq!(contract.request_body_kind().as_str(), body);
        assert_eq!(contract.response_shape_name(), response);
        assert_eq!(
            contract.response().as_str(),
            if response.is_some() { "json" } else { "empty" }
        );
        let statuses: &[u16] = if response.is_some() { &[200] } else { &[204] };
        assert_eq!(contract.success_statuses(), statuses);
        assert_eq!(
            contract.is_no_store(),
            path.starts_with("/api/v1/notifications")
        );
        assert!(!contract.session_cookie_is_set());
        assert_eq!(
            contract.csrf_mode(),
            if method == "GET" {
                Csrf::NotApplicable
            } else {
                Csrf::Required
            }
        );
        assert_eq!(
            contract.limits().max_body_bytes,
            if body == "multipart" {
                super::super::UPLOAD_BODY_LIMIT
            } else {
                0
            }
        );
        assert_eq!(
            contract.limits().timeout,
            std::time::Duration::from_secs(10)
        );
        let params: Vec<_> = contract
            .path_params()
            .iter()
            .map(|param| (param.name, param.kind))
            .collect();
        let expected = if path.contains("{id}") {
            vec![("id", ParamType::String)]
        } else {
            vec![]
        };
        assert_eq!(params, expected);
        let list = method == "GET" && (path == "/api/v1/news" || path == "/api/v1/admin/news");
        assert_eq!(
            contract.query_shape_name(),
            if list { Some("NewsQuery") } else { None }
        );
        let params: Vec<_> = contract
            .query_params()
            .iter()
            .map(|param| (param.name, param.kind))
            .collect();
        let expected = if list {
            vec![
                ("limit", ParamType::String),
                ("skip", ParamType::String),
                ("order", ParamType::String),
                ("tags", ParamType::StringArray),
                ("search", ParamType::String),
            ]
        } else {
            vec![]
        };
        assert_eq!(params, expected, "{method} {path}");
    }
}

#[test]
fn news_and_notification_policy_matrix_preserves_account_and_system_scopes() {
    let inventory = built().inventory();
    let owner = role_rights(Role::Admin);
    for (method, path, right, _, _, _) in NEWS_ROUTES {
        let policy = &inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap()
            .policy;
        let admin = path.starts_with("/api/v1/admin/");
        let granted = RightSet::from_rights(&[Right::new(right).unwrap()]);
        let empty = RightSet::empty();
        for (who, principal, allowed) in [
            (
                "user",
                session(Role::User, SessionStage::Authenticated),
                !admin,
            ),
            (
                "admin",
                session(Role::Admin, SessionStage::Authenticated),
                true,
            ),
            (
                "pending",
                session(Role::Admin, SessionStage::MfaPending),
                false,
            ),
            (
                "store",
                Principal::Session(Session::new(
                    Role::Admin,
                    SessionStage::Authenticated,
                    SessionClass::Store,
                    5,
                )),
                false,
            ),
            (
                "device with right",
                Principal::Device(Device::new(&granted, &owner)),
                !admin,
            ),
            (
                "device without right",
                Principal::Device(Device::new(&empty, &owner)),
                false,
            ),
            (
                "personal with right",
                Principal::Token(Token::new(TokenKind::Personal, &granted, &owner)),
                !admin,
            ),
            (
                "personal without right",
                Principal::Token(Token::new(TokenKind::Personal, &empty, &owner)),
                false,
            ),
            (
                "system with right",
                Principal::Token(Token::new(TokenKind::Service, &granted, &owner)),
                admin,
            ),
            (
                "system without right",
                Principal::Token(Token::new(TokenKind::Service, &empty, &owner)),
                false,
            ),
            (
                "broad admin system",
                token(&["admin:manage"], owner.clone()),
                false,
            ),
            ("setup", table().0.get("setup").unwrap().clone(), false),
            ("anonymous", Principal::Anonymous, false),
        ] {
            let expected = if allowed {
                Decision::Allow
            } else if principal.is_anonymous() {
                Decision::Unauthenticated
            } else {
                Decision::Forbidden
            };
            assert_eq!(policy.decide(&principal), expected, "{method} {path} {who}");
        }
    }
}

#[test]
fn news_and_notification_router_matrix_gates_placeholders_and_cache_rules() {
    let router = router();
    for (method, path, _, _, _, _) in NEWS_ROUTES {
        let admin = path.starts_with("/api/v1/admin/");
        for (who, credential, status) in [
            ("user", Some(cookie("user")), if admin { 403 } else { 501 }),
            ("admin", Some(cookie("admin")), 501),
            ("pending", Some(cookie("admin-pending")), 403),
            ("store", Some(cookie("store")), 403),
            (
                "scoped system",
                Some(bearer("tok-catalog-admin")),
                if admin { 501 } else { 403 },
            ),
            ("broad system", Some(bearer("tok-admin")), 403),
            (
                "personal",
                Some(bearer("tok-catalog-personal")),
                if admin { 403 } else { 501 },
            ),
            (
                "device",
                Some(bearer("device-catalog-admin")),
                if admin { 403 } else { 501 },
            ),
            ("setup", Some(bearer("setup")), 403),
            ("anonymous", None, 401),
        ] {
            let reply = call(&router, method, path, credential);
            assert_eq!(reply.status.as_u16(), status, "{method} {path} {who}");
            if path.starts_with("/api/v1/notifications") {
                assert_eq!(cache_control(&reply), Some("no-store"));
            }
        }
    }
}

#[test]
fn news_multipart_and_notification_mutations_enforce_limits_media_type_and_csrf() {
    let router = router();
    let path = "/api/v1/admin/news";
    let multipart = (
        "content-type",
        "multipart/form-data; boundary=fixture".to_owned(),
    );
    assert_eq!(
        send(&router, "POST", path, &[cookie("admin"), origin()]).status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(&router, "POST", path, &[cookie("admin"), multipart.clone()]).status,
        StatusCode::FORBIDDEN
    );
    for (length, status) in [
        (super::super::UPLOAD_BODY_LIMIT, StatusCode::NOT_IMPLEMENTED),
        (
            super::super::UPLOAD_BODY_LIMIT + 1,
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let reply = send(
            &router,
            "POST",
            path,
            &[
                cookie("admin"),
                origin(),
                multipart.clone(),
                ("content-length", length.to_string()),
            ],
        );
        assert_eq!(reply.status, status);
    }
    for (method, path, _, _, _, _) in NEWS_ROUTES {
        if method != "GET" && path.starts_with("/api/v1/notifications") {
            assert_eq!(
                send(&router, method, path, &[cookie("user")]).status,
                StatusCode::FORBIDDEN,
                "{method} {path}"
            );
            assert_eq!(
                call(&router, method, path, Some(cookie("user"))).status,
                StatusCode::NOT_IMPLEMENTED
            );
        }
    }
}

#[test]
fn settings_profiles_and_devices_require_account_credentials_with_their_right() {
    let inventory = built().inventory();
    let owner = role_rights(Role::Admin);
    for (method, path, right, store_allowed) in [
        ("GET", "/api/v1/settings", "settings:read", true),
        ("GET", "/api/v1/user/{id}", "profile:read", true),
        ("GET", "/api/v1/user/client", "clients:read", false),
        (
            "DELETE",
            "/api/v1/user/client/{id}",
            "clients:revoke",
            false,
        ),
    ] {
        let policy = &inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap()
            .policy;
        assert_eq!(
            policy.requirement().unwrap().session(),
            SessionKind::Account
        );
        let granted = RightSet::from_rights(&[Right::new(right).unwrap()]);
        for kind in [TokenKind::Personal, TokenKind::Service] {
            let principal = Principal::Token(Token::new(kind, &granted, &owner));
            let expected = if kind == TokenKind::Personal {
                Decision::Allow
            } else {
                Decision::Forbidden
            };
            assert_eq!(
                policy.decide(&principal),
                expected,
                "{method} {path} {kind:?}"
            );
        }
        assert_eq!(
            policy.decide(&Principal::Device(Device::new(&granted, &owner))),
            Decision::Allow
        );
        assert_eq!(
            policy.decide(&Principal::Device(Device::new(&RightSet::empty(), &owner))),
            Decision::Forbidden
        );
        let store = Principal::Session(Session::new(
            Role::User,
            SessionStage::Authenticated,
            SessionClass::Store,
            5,
        ));
        assert_eq!(
            policy.decide(&store),
            if store_allowed {
                Decision::Allow
            } else {
                Decision::Forbidden
            }
        );
    }
}
