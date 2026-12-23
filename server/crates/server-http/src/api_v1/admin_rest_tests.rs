// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::registry::{Csrf, ParamType};
use server_domain::policy::{Decision, SessionKind};
use server_domain::principal::Device;

/// Method, path, scoped right (or special policy), request/body/answer/query/parameters, no-store.
type ExpectedRest = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static [&'static str],
    bool,
);

const REST_ROUTES: [ExpectedRest; 28] = [
    (
        "GET",
        "/api/v1/admin",
        "probe",
        None,
        "none",
        "AdminAccess",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/depot",
        "depot:read",
        None,
        "none",
        "AdminDepots",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/depot",
        "depot:new",
        Some("AdminDepotCreate"),
        "json",
        "AdminDepot",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/depot/upload",
        "depot:upload:new",
        Some("AdminDepotUpload"),
        "json",
        "AdminDepotUploaded",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/groups",
        "user:read",
        None,
        "none",
        "AdminGroups",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/groups",
        "user:delete",
        Some("AdminGroupWrite"),
        "json",
        "AdminGroup",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/groups/{id}",
        "user:read",
        None,
        "none",
        "AdminGroupDetail",
        None,
        &[],
        true,
    ),
    (
        "PATCH",
        "/api/v1/admin/groups/{id}",
        "user:delete",
        Some("AdminGroupWrite"),
        "json",
        "AdminGroup",
        None,
        &[],
        true,
    ),
    (
        "DELETE",
        "/api/v1/admin/groups/{id}",
        "user:delete",
        None,
        "none",
        "UserDeleted",
        None,
        &[],
        true,
    ),
    (
        "PATCH",
        "/api/v1/admin/groups/{id}/members",
        "user:delete",
        Some("AdminGroupMembersPatch"),
        "json",
        "AdminGroupMembers",
        None,
        &[],
        true,
    ),
    (
        "PATCH",
        "/api/v1/admin/groups/{id}/ratings",
        "user:delete",
        Some("AdminGroupRatingsPatch"),
        "json",
        "AdminBannedRatings",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/home",
        "game:read",
        None,
        "none",
        "AdminHome",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/import/game",
        "import:game:read",
        None,
        "none",
        "AdminImportGames",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/import/game",
        "import:game:new",
        Some("AdminImportGame"),
        "json",
        "AdminImportTask",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/import/game/search",
        "import:game:read",
        None,
        "none",
        "AdminImportSearchResults",
        Some("AdminImportSearchQuery"),
        &["q"],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/import/massversion",
        "import:version:read",
        None,
        "none",
        "AdminMassVersionGames",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/import/massversion",
        "import:version:new",
        Some("AdminMassVersionImport"),
        "json",
        "AdminImportTask",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/import/version",
        "import:version:read",
        None,
        "none",
        "AdminImportVersions",
        Some("AdminImportVersionQuery"),
        &["id"],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/import/version",
        "import:version:new",
        Some("AdminImportVersion"),
        "json",
        "AdminImportTask",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/import/version/preload",
        "import:version:read",
        None,
        "none",
        "AdminVersionPreload",
        Some("AdminVersionPreloadQuery"),
        &["id", "type", "version"],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/search/game",
        "search",
        None,
        "none",
        "AdminGameSearchResults",
        Some("AdminGameSearchQuery"),
        &["q", "type"],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/services",
        "maintenance:read",
        None,
        "none",
        "AdminServices",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/settings/dummy-data",
        "account",
        None,
        "none",
        "AdminSettingsDummyData",
        None,
        &[],
        true,
    ),
    (
        "PATCH",
        "/api/v1/admin/settings",
        "settings:update",
        Some("AdminSettingsPatch"),
        "json",
        "ServerSettings",
        None,
        &[],
        false,
    ),
    (
        "POST",
        "/api/v1/admin/settings/logo",
        "settings:update",
        Some("AdminSettingsLogoForm"),
        "multipart",
        "AdminSettingsLogo",
        None,
        &[],
        false,
    ),
    (
        "GET",
        "/api/v1/admin/task",
        "task:read",
        None,
        "none",
        "AdminTasks",
        None,
        &[],
        true,
    ),
    (
        "POST",
        "/api/v1/admin/task",
        "task:start",
        Some("AdminTaskStart"),
        "json",
        "AdminTaskStarted",
        None,
        &[],
        true,
    ),
    (
        "GET",
        "/api/v1/admin/task/{id}",
        "task:read",
        None,
        "none",
        "AdminTaskDetail",
        Some("AdminTaskQuery"),
        &["after"],
        true,
    ),
];

fn scoped_names(name: &'static str) -> Vec<&'static str> {
    match name {
        "probe" => vec![],
        "account" => vec!["settings:read"],
        "search" => vec!["game:read", "depot:read"],
        name => vec![name],
    }
}

#[test]
fn admin_rest_contracts_are_registered() {
    let inventory = built().inventory();
    for (method, path, name, request, body, answer, query, params, no_store) in REST_ROUTES {
        let info = inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap();
        let contract = &info.contract;
        assert_eq!(contract.request_shape_name(), request, "{method} {path}");
        assert_eq!(
            contract.request_body_kind().as_str(),
            body,
            "{method} {path}"
        );
        assert_eq!(
            contract.response_shape_name(),
            Some(answer),
            "{method} {path}"
        );
        assert_eq!(contract.query_shape_name(), query, "{method} {path}");
        assert_eq!(contract.is_no_store(), no_store, "{method} {path}");
        assert!(!contract.session_cookie_is_set());
        let members = path.ends_with("/members");
        assert_eq!(
            contract.response().as_str(),
            if members { "json-or-empty" } else { "json" }
        );
        let statuses: &[u16] = if members { &[200, 204] } else { &[200] };
        assert_eq!(contract.success_statuses(), statuses);
        assert_eq!(
            contract.csrf_mode(),
            if method == "GET" {
                Csrf::NotApplicable
            } else {
                Csrf::Required
            }
        );
        let limit = match body {
            "multipart" => super::super::UPLOAD_BODY_LIMIT,
            "json" if path.ends_with("/depot/upload") => super::super::UPLOAD_BODY_LIMIT,
            "json" if path.ends_with("/members") || path.ends_with("/massversion") => {
                super::super::LARGE_JSON_BODY_LIMIT
            }
            "json" => super::super::JSON_BODY_LIMIT,
            _ => 0,
        };
        assert_eq!(contract.limits().max_body_bytes, limit);
        assert_eq!(
            contract.limits().timeout,
            std::time::Duration::from_secs(10)
        );
        let actual: Vec<&str> = contract
            .query_params()
            .iter()
            .map(|param| {
                assert_eq!(param.kind, ParamType::String);
                param.name
            })
            .collect();
        assert_eq!(actual, params);
        let actual: Vec<(&str, ParamType)> = contract
            .path_params()
            .iter()
            .map(|param| (param.name, param.kind))
            .collect();
        let expected = if path.contains("{id}") {
            vec![("id", ParamType::String)]
        } else {
            vec![]
        };
        assert_eq!(actual, expected);
        if name == "probe" {
            assert!(info.policy.public_reason().is_some());
            continue;
        }
        let requirement = info.policy.requirement().unwrap();
        assert_eq!(
            requirement.session(),
            if name == "account" {
                SessionKind::Account
            } else {
                SessionKind::Administration
            }
        );
        assert_eq!(requirement.mfa().as_str(), "not_required");
        assert_eq!(requirement.fresh_login_within_secs(), None);
        let mut named: Vec<Right> = scoped_names(name)
            .into_iter()
            .map(|name| Right::new(name).unwrap())
            .collect();
        named.sort();
        if name == "search" {
            assert!(requirement.rights().is_empty());
            assert_eq!(requirement.any_rights(), named);
        } else {
            assert_eq!(requirement.rights(), named);
            assert!(requirement.any_rights().is_empty());
        }
    }
}

#[test]
fn complete_membership_and_mass_import_payloads_fit_the_large_json_contracts() {
    use serde_json::json;
    use server_api_types::contracts::admin_groups::AdminGroupMembersPatch;
    use server_api_types::contracts::admin_import::AdminMassVersionImport;

    let selection = json!({
        "id": "00000000-0000-4000-8000-000000000000",
        "version": {
            "type": "local",
            "identifier": "library-directory/game-directory/release-directory",
            "name": "Release version"
        },
        "setupMode": false
    });
    let imports: AdminMassVersionImport =
        serde_json::from_value(json!({ "versions": vec![selection; 600] })).unwrap();
    let members: AdminGroupMembersPatch = serde_json::from_value(json!({
        "userIds": vec!["00000000-0000-4000-8000-000000000000"; 3_000]
    }))
    .unwrap();
    let inventory = built().inventory();
    for (method, path, bytes) in [
        (
            "POST",
            "/api/v1/admin/import/massversion",
            serde_json::to_vec(&imports).unwrap(),
        ),
        (
            "PATCH",
            "/api/v1/admin/groups/{id}/members",
            serde_json::to_vec(&members).unwrap(),
        ),
    ] {
        let length = u64::try_from(bytes.len()).unwrap();
        let contract = &inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap()
            .contract;
        assert!(length > super::super::JSON_BODY_LIMIT, "{method} {path}");
        assert!(
            length <= contract.limits().max_body_bytes,
            "{method} {path}"
        );
        assert_eq!(contract.limits().max_body_bytes, 1024 * 1024);
    }
}

#[test]
fn admin_rest_policy_matrix_preserves_scopes_and_account_credentials() {
    let inventory = built().inventory();
    let owner = role_rights(Role::Admin);
    for (method, path, name, _, _, _, _, _, _) in REST_ROUTES {
        let policy = &inventory
            .iter()
            .find(|info| info.method == method && info.path == path)
            .unwrap()
            .policy;
        let named: Vec<Right> = scoped_names(name)
            .into_iter()
            .map(|name| Right::new(name).unwrap())
            .collect();
        let granted = RightSet::from_rights(&named);
        let service =
            |rights: &RightSet| Principal::Token(Token::new(TokenKind::Service, rights, &owner));
        let probe = name == "probe";
        let account = name == "account";
        for (who, principal, allowed) in [
            (
                "user",
                session(Role::User, SessionStage::Authenticated),
                probe || account,
            ),
            (
                "admin",
                session(Role::Admin, SessionStage::Authenticated),
                true,
            ),
            (
                "pending",
                session(Role::Admin, SessionStage::MfaPending),
                probe,
            ),
            (
                "store",
                Principal::Session(Session::synthetic(
                    Role::Admin,
                    SessionStage::Authenticated,
                    SessionClass::Store,
                    5,
                )),
                probe || account,
            ),
            (
                "device with right",
                Principal::Device(Device::new(&granted, &owner)),
                probe || account,
            ),
            (
                "device without right",
                Principal::Device(Device::new(&RightSet::empty(), &owner)),
                probe,
            ),
            (
                "personal with right",
                Principal::Token(Token::new(TokenKind::Personal, &granted, &owner)),
                probe || account,
            ),
            (
                "personal without right",
                Principal::Token(Token::new(TokenKind::Personal, &RightSet::empty(), &owner)),
                probe,
            ),
            ("scoped system", service(&granted), !account),
            ("unscoped system", service(&RightSet::empty()), probe),
            (
                "broad admin system",
                service(&RightSet::from_rights(&[
                    Right::new("admin:manage").unwrap()
                ])),
                probe,
            ),
            ("anonymous", Principal::Anonymous, probe),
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
        // Each alternative alone must suffice; no inferred administration right.
        if name == "search" {
            for right in named {
                assert_eq!(
                    policy.decide(&service(&RightSet::from_rights(&[right]))),
                    Decision::Allow
                );
            }
        }
    }
}

#[test]
fn admin_rest_router_gates_every_route_and_preserves_probe_access() {
    let router = router();
    for (method, path, name, _, _, _, _, _, _) in REST_ROUTES {
        let probe = name == "probe";
        let account = name == "account";
        for (who, credential, expected) in [
            ("admin", Some(cookie("admin")), 501),
            (
                "user",
                Some(cookie("user")),
                if probe || account { 501 } else { 403 },
            ),
            (
                "store",
                Some(cookie("store")),
                if probe || account { 501 } else { 403 },
            ),
            (
                "pending",
                Some(cookie("admin-pending")),
                if probe { 501 } else { 403 },
            ),
            (
                "all scoped system",
                Some(bearer("tok-catalog-admin")),
                if account { 403 } else { 501 },
            ),
            (
                "personal admin",
                Some(bearer("tok-catalog-personal")),
                if probe || account { 501 } else { 403 },
            ),
            (
                "device admin",
                Some(bearer("device-catalog-admin")),
                if probe || account { 501 } else { 403 },
            ),
            (
                "broad system",
                Some(bearer("tok-admin")),
                if probe { 501 } else { 403 },
            ),
            ("anonymous", None, if probe { 501 } else { 401 }),
        ] {
            let status = call(&router, method, path, credential).status.as_u16();
            if expected == 501 && HANDLED.contains(&(method, path)) {
                assert!(![401, 403].contains(&status), "{method} {path} {who}");
            } else {
                assert_eq!(status, expected, "{method} {path} {who}");
            }
        }
    }
}

#[test]
fn scoped_system_tokens_cannot_escape_their_administration_area() {
    let inventory = built().inventory();
    for name in [
        "depot:read",
        "user:read",
        "import:game:read",
        "import:version:read",
        "maintenance:read",
        "settings:update",
        "task:read",
    ] {
        let principal = token(&[name], role_rights(Role::Admin));
        for (method, path, scope, _, _, _, _, _, _) in REST_ROUTES {
            let policy = &inventory
                .iter()
                .find(|info| info.method == method && info.path == path)
                .unwrap()
                .policy;
            let allowed =
                scope == "probe" || scope == name || (scope == "search" && name == "depot:read");
            assert_eq!(
                policy.decide(&principal),
                if allowed {
                    Decision::Allow
                } else {
                    Decision::Forbidden
                },
                "{name} on {method} {path}"
            );
        }
        for path in ["/api/v1/admin/users", "/api/v1/admin/auth/invitation"] {
            let policy = &inventory
                .iter()
                .find(|info| info.method == "GET" && info.path == path)
                .unwrap()
                .policy;
            let expected = if path == "/api/v1/admin/users" && name == "user:read" {
                Decision::Allow
            } else {
                Decision::Forbidden
            };
            assert_eq!(policy.decide(&principal), expected, "{name} on {path}");
        }
    }
}

#[test]
fn logo_multipart_limit_media_type_and_csrf_are_enforced_before_the_placeholder() {
    let router = router();
    let path = "/api/v1/admin/settings/logo";
    let multipart = (
        "content-type",
        "multipart/form-data; boundary=fixture".to_owned(),
    );
    assert_eq!(
        call(&router, "POST", path, Some(cookie("admin"))).status,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(
        send(&router, "POST", path, &[cookie("admin"), origin()]).status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(&router, "POST", path, &[cookie("admin"), multipart.clone()]).status,
        StatusCode::FORBIDDEN
    );
    let oversized = (
        "content-length",
        (super::super::UPLOAD_BODY_LIMIT + 1).to_string(),
    );
    assert_eq!(
        send(
            &router,
            "POST",
            path,
            &[cookie("admin"), origin(), multipart.clone(), oversized]
        )
        .status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let exact = (
        "content-length",
        super::super::UPLOAD_BODY_LIMIT.to_string(),
    );
    assert_eq!(
        send(
            &router,
            "POST",
            path,
            &[cookie("admin"), origin(), multipart, exact]
        )
        .status,
        StatusCode::NOT_IMPLEMENTED
    );
    // The manifest submission is JSON, so it needs no multipart content type.
    assert_eq!(
        call(
            &router,
            "POST",
            "/api/v1/admin/depot/upload",
            Some(cookie("admin"))
        )
        .status,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/v1/admin/depot/upload",
            &[cookie("admin")]
        )
        .status,
        StatusCode::FORBIDDEN
    );
}

#[test]
fn administrative_reads_and_json_or_empty_members_answers_are_not_cached() {
    let router = router();
    for (method, path, _, _, _, _, _, _, no_store) in REST_ROUTES {
        if no_store {
            let reply = call(&router, method, path, Some(cookie("admin")));
            assert!(
                reply.status == StatusCode::NOT_IMPLEMENTED || HANDLED.contains(&(method, path))
            );
            assert_eq!(cache_control(&reply), Some("no-store"));
        }
    }
}
