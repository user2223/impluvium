// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

fn generated() -> BTreeMap<String, String> {
    files(&crate::registry::application()).unwrap()
}

#[test]
fn generations_have_identical_complete_file_sets_and_bytes() {
    let first = generated();
    assert_eq!(first, generated());
    assert_eq!(
        first.keys().map(String::as_str).collect::<Vec<_>>(),
        ["index.ts", "inventory.json", "routes.ts", "sockets.ts"]
    );
    assert!(first["routes.ts"].contains("satisfies RegistryMetadata<RegistryRouteMap>"));
    assert!(first["routes.ts"].contains("FormData"));
    assert!(first["routes.ts"].contains("ReadableStream<Uint8Array>"));
    assert!(first["index.ts"].contains("export * from \"./sockets\";"));
    for content in first.values() {
        assert!(!content.contains('\r'));
        assert!(content.ends_with('\n'));
    }
}

#[test]
fn client_scope_is_complete_and_exclusions_are_typed_and_exact() {
    let registry = crate::registry::application();
    let inventory = registry.inventory();
    validate_scope(&inventory).unwrap();
    let document: Value = serde_json::from_str(&generated()["inventory.json"]).unwrap();
    assert_eq!(
        document["routes"].as_object().unwrap().len(),
        inventory.len() - CLIENT_EXCLUSIONS.len()
    );
    assert_eq!(document["excluded"].as_array().unwrap().len(), 5);
    assert!(
        document["routes"]
            .as_object()
            .unwrap()
            .keys()
            .all(|key| !key.starts_with("HEAD "))
    );
    let mut missing = inventory.clone();
    missing.retain(|info| info.path != "/auth/oidc");
    assert!(validate_scope(&missing).unwrap_err().contains("stale"));
    let mut added = inventory;
    let mut extra = added[0].clone();
    extra.path = "/unclassified".to_owned();
    added.push(extra);
    assert!(validate_scope(&added).unwrap_err().contains("unclassified"));
}

#[test]
fn metadata_preserves_wire_codecs_answers_and_cookie_headers() {
    let registry = crate::registry::application();
    let inventory = registry.inventory();
    let metadata = |method: &str, path: &str| {
        client_metadata(
            inventory
                .iter()
                .find(|info| info.method == method && info.path == path)
                .unwrap(),
        )
    };
    assert_eq!(
        metadata("GET", "/api/v1")["answers"][0]["shape"],
        "ServerInfo"
    );
    let setup = metadata("POST", "/api/v1/setup");
    assert_eq!(setup["answers"][0]["kind"], "empty");
    assert_eq!(setup["answers"][0]["status"], 204);
    assert!(setup["answers"][0]["shape"].is_null());
    let claim = metadata("GET", "/api/v1/client/auth");
    assert_eq!(claim["head"], false);
    assert_eq!(claim["csrf"]["mode"], "same_origin_get");
    assert_eq!(
        claim["request"]["headers"][0]["name"],
        "X-Impluvium-Pairing"
    );
    let lookup = metadata("GET", "/api/v1/client/auth/code");
    assert_eq!(lookup["answers"][0]["kind"], "text");
    assert_eq!(lookup["answers"][0]["status"], 200);
    let mut headers: Vec<_> = lookup["answers"][0]["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|header| header["name"].as_str().unwrap())
        .collect();
    headers.sort_unstable();
    assert_eq!(headers, ["Cache-Control", "Content-Type"]);
    assert_eq!(lookup["head"], true);
    assert_eq!(lookup["query"]["shape"], "PairingCodeQuery");
    let upload = metadata("POST", "/api/v1/admin/settings/logo");
    assert_eq!(upload["request"]["codec"], "multipart");
    assert_eq!(upload["request"]["shape"], "AdminSettingsLogoForm");
    let object = metadata("GET", "/api/v1/object/{id}");
    assert_eq!(object["head"], true);
    assert_eq!(object["answers"][0]["kind"], "binary");
    assert_eq!(object["answers"][1]["kind"], "empty");
    assert!(object["answers"][1]["shape"].is_null());
    assert_eq!(object["request"]["headers"][0]["name"], "If-None-Match");
    assert_eq!(
        metadata("GET", "/api/v1/emoji/{codepoint}")["answers"][0]["kind"],
        "stream"
    );
    let redirect = metadata("GET", "/api/v1/auth/oidc/callback");
    assert_eq!(redirect["answers"][0]["kind"], "redirect");
    assert_eq!(redirect["session_cookie"]["http_only"], true);
    assert_eq!(
        redirect["session_cookie"]["secure_name"],
        crate::auth::SECURE_COOKIE_NAME
    );
    assert_eq!(redirect["no_store"], true);
    for path in ["/api/v1/news", "/api/v1/admin/news"] {
        let news = metadata("GET", path);
        let tags = news["query"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == "tags")
            .unwrap();
        assert_eq!(tags["type"], "string-array");
        assert_eq!(tags["codec"], "repeated-key");
    }
    let store = metadata("GET", "/api/v1/store");
    assert!(
        store["query"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "tags" && field["codec"] == "csv")
    );
}

#[test]
fn sockets_export_directional_payloads_without_http_fetch_keys() {
    let registry = crate::registry::application();
    let files = files(&registry).unwrap();
    let document: Value = serde_json::from_str(&files["inventory.json"]).unwrap();
    let sockets = document["websockets"].as_object().unwrap();
    assert_eq!(sockets.len(), 3);
    for (path, right, server_text, server_json, client_text) in [
        (
            "/api/v1/admin/system-data/ws",
            Some("system-data:listen"),
            "SocketUnauthenticated",
            "SystemData",
            None,
        ),
        (
            "/api/v1/notifications/ws",
            Some("notifications:listen"),
            "SocketUnauthenticated",
            "Notification",
            None,
        ),
        (
            "/api/v1/task",
            None,
            "TaskServerText",
            "TaskMessage",
            Some("TaskClientText"),
        ),
    ] {
        let entry = &sockets[path];
        assert_eq!(entry["method"], "GET");
        assert_eq!(entry["path"], path);
        assert_eq!(entry["transport"], "websocket");
        assert_eq!(entry["upgrade_status"], 101);
        assert_eq!(entry["csrf"]["mode"], "required");
        assert_eq!(
            entry["policy"]["rights"],
            json!(right.into_iter().collect::<Vec<_>>())
        );
        assert_eq!(
            entry["policy"]["session"],
            if right.is_some() { "account" } else { "any" }
        );
        assert_eq!(
            entry["server_to_client"],
            json!({ "text": server_text, "json": server_json })
        );
        assert_eq!(
            entry["client_to_server"],
            json!({ "text": client_text, "json": null })
        );
        let key = format!("GET {path}");
        assert!(document["routes"].get(key.as_str()).is_none());
        assert!(!files["routes.ts"].contains(path));
        let client = shape_type(client_text);
        assert!(files["sockets.ts"].contains(&format!(
            "SocketContract<{path:?}, SocketMessages<S.{server_text}, S.{server_json}>, SocketMessages<{client}, never>>"
        )));
    }
    let directory =
        std::env::temp_dir().join(format!("registry-socket-shapes-{}", std::process::id()));
    export_shapes(&registry, &directory).unwrap();
    for name in [
        "Notification",
        "SystemData",
        "TaskMessage",
        "TaskLog",
        "SocketUnauthenticated",
        "TaskServerText",
        "TaskClientText",
    ] {
        assert!(directory.join(format!("{name}.ts")).is_file(), "{name}");
    }
    let client_text = std::fs::read_to_string(directory.join("TaskClientText.ts")).unwrap();
    assert!(client_text.contains("`connect/${string}`"));
    let server_text = std::fs::read_to_string(directory.join("TaskServerText.ts")).unwrap();
    for frame in [
        "\"connect\"",
        "\"unauthenticated\"",
        "`disconnect/${string}`",
        "`error/${string}/${string}/${string}`",
    ] {
        assert!(server_text.contains(frame), "{frame}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn removed_used_import_is_drift() {
    let expected = generated();
    let mut actual = expected.clone();
    let routes = actual.get_mut("routes.ts").unwrap();
    *routes = routes.replace("import type * as S from \"../shapes\";\n", "");
    assert_ne!(expected, actual);
    assert!(
        compare_files(&expected, &actual)
            .unwrap_err()
            .contains("changed")
    );
}

#[test]
fn removed_imported_file_is_drift() {
    let expected = generated();
    let mut actual = expected.clone();
    actual.remove("routes.ts");
    assert!(
        compare_files(&expected, &actual)
            .unwrap_err()
            .contains("missing")
    );
}

#[test]
fn nested_stray_and_altered_output_are_drift() {
    let expected = generated();
    let mut actual = expected.clone();
    actual.insert("nested/stray.ts".to_owned(), "export {};\n".to_owned());
    assert!(
        compare_files(&expected, &actual)
            .unwrap_err()
            .contains("stray")
    );
    actual.remove("nested/stray.ts");
    actual
        .get_mut("routes.ts")
        .unwrap()
        .push_str("// changed\n");
    assert!(compare_files(&expected, &actual).is_err());
    compare_files(&expected, &expected).unwrap();
}

#[test]
fn recursive_disk_check_detects_drift_without_repairing() {
    let directory = std::env::temp_dir().join(format!("registry-route-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let registry = crate::registry::application();
    synchronize(&registry, &directory, false).unwrap();
    synchronize(&registry, &directory, true).unwrap();
    let second = directory.with_extension("second");
    synchronize(&registry, &second, false).unwrap();
    assert_eq!(
        read_files(&directory).unwrap(),
        read_files(&second).unwrap()
    );
    std::fs::create_dir_all(directory.join("nested")).unwrap();
    std::fs::write(directory.join("nested/stray.ts"), "stray\n").unwrap();
    let before = read_files(&directory).unwrap();
    assert!(synchronize(&registry, &directory, true).is_err());
    assert_eq!(before, read_files(&directory).unwrap());
    std::fs::remove_dir_all(directory).unwrap();
    std::fs::remove_dir_all(second).unwrap();
}
