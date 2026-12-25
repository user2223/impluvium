// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use serde_json::{Value, json};

use super::admin_depot::*;
use super::admin_groups::*;
use super::admin_import::*;
use super::admin_settings::*;
use super::admin_system::*;
use super::admin_tasks::*;
use super::catalog_tests::game;
use super::tests::round_trip;
use crate::TS;

const DATE: &str = "2026-01-01T00:00:00.000Z";

fn group() -> Value {
    json!({ "id": "group", "name": "Group", "description": "", "createdAt": DATE,
        "updatedAt": DATE })
}

fn source() -> Value {
    json!({ "id": "source", "name": "Library", "backend": "Filesystem", "working": true,
        "options": { "password": "secret-marker" } })
}

fn selected_version() -> Value {
    json!({ "type": "depot", "name": "release", "identifier": "version" })
}

#[test]
fn depot_records_and_nested_manifest_secrets_are_redacted() {
    let depot =
        json!({ "id": "depot", "endpoint": "endpoint-secret-marker", "key": "secret-marker" });
    let depots: AdminDepots = round_trip(json!([depot.clone()]));
    let _: AdminDepot = round_trip(depot);
    let create: AdminDepotCreate = round_trip(json!({ "endpoint": "endpoint-secret-marker" }));
    for debug in [format!("{depots:?}"), format!("{create:?}")] {
        assert!(debug.contains("[redacted]"));
        assert!(!debug.contains("secret-marker"));
    }
    let upload: AdminDepotUpload = round_trip(json!({ "gameId": "game", "versionName": "release",
        "manifest": { "version": "2", "size": "18446744073709551615", "key": vec![173; 16],
            "chunks": { "chunk-a": { "checksum": "checksum", "iv": vec![172; 16],
                "files": [{ "filename": "game", "start": "9007199254740993",
                    "length": "42", "permissions": 493 }] } } }, "fileList": ["game"] }));
    let debug = format!("{upload:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("173") && !debug.contains("172"));
    let _: AdminDepotUploaded = round_trip(json!({ "id": "version" }));
}

#[test]
fn manifest_decimal_ranges_fixed_arrays_and_version_are_checked() {
    let base = json!({ "version": "2", "size": "9007199254740993", "key": vec![0; 16],
        "chunks": { "chunk-a": { "checksum": "checksum", "iv": vec![0; 16], "files": [] },
            "chunk-b": { "checksum": "other", "iv": vec![1; 16], "files": [] } } });
    let _: DepotManifest = round_trip(base.clone());
    let mut empty = base.clone();
    empty["chunks"] = json!({});
    let _: DepotManifest = round_trip(empty);
    let mut invalid = base.clone();
    invalid["chunks"]["chunk-a"]["iv"] = json!(vec![0; 15]);
    assert!(serde_json::from_value::<DepotManifest>(invalid).is_err());
    assert!(
        !crate::export::declared_names()
            .unwrap()
            .iter()
            .any(|name| name == "DepotManifestChunks")
    );
    for (field, invalid) in [
        ("size", json!(42)),
        ("key", json!(vec![0; 15])),
        ("key", json!(vec![256; 16])),
        ("version", json!("3")),
    ] {
        let mut value = base.clone();
        value[field] = invalid;
        assert!(
            serde_json::from_value::<DepotManifest>(value).is_err(),
            "{field}"
        );
    }
    for field in ["start", "length"] {
        let mut file = json!({ "filename": "file", "start": "0", "length": "0", "permissions": 0 });
        file[field] = json!(1);
        assert!(serde_json::from_value::<DepotManifestFile>(file).is_err());
    }
}

#[test]
fn group_projections_keep_counts_members_and_ratings_separate() {
    let mut list = group();
    list["_count"] = json!({ "users": 2, "bannedAgeRatings": 1 });
    let _: AdminGroups = round_trip(json!([list]));
    let rating =
        json!({ "id": "rating", "organization": "PEGI", "rating": "18", "userGroupId": "group" });
    let users = json!([{ "id": "user", "username": "account", "displayName": "Account" }]);
    let mut detail = group();
    detail["users"] = users.clone();
    detail["bannedAgeRatings"] = json!([rating.clone()]);
    let _: AdminGroupDetail = round_trip(detail);
    let mut members = group();
    members["users"] = users;
    let answer: AdminGroupMembers = round_trip(members);
    assert!(
        serde_json::to_value(answer)
            .unwrap()
            .get("bannedAgeRatings")
            .is_none()
    );
    assert!(serde_json::from_value::<AdminGroupMembers>(Value::Null).is_err());
    let _: AdminBannedRatings = round_trip(json!([rating]));
    let _: AdminGroup = round_trip(group());
}

#[test]
fn group_writes_validate_required_names_optional_description_and_path_ids() {
    let absent: AdminGroupWrite = round_trip(json!({ "name": "Group" }));
    assert!(absent.is_valid() && absent.description.is_none());
    let _: AdminGroupWrite = round_trip(json!({ "name": "Group", "description": "" }));
    assert!(serde_json::from_value::<AdminGroupWrite>(json!({ "description": "" })).is_err());
    assert!(
        serde_json::from_value::<AdminGroupWrite>(json!({ "name": "Group", "description": null }))
            .is_err()
    );
    for name in ["", "a", &"a".repeat(51)] {
        let body: AdminGroupWrite = serde_json::from_value(json!({ "name": name })).unwrap();
        assert!(!body.is_valid());
    }
    for id in ["", "opaque"] {
        let params: AdminGroupParams = round_trip(json!({ "id": id }));
        assert_eq!(params.is_valid(), !id.is_empty());
    }
    let _: AdminGroupMembersPatch = round_trip(json!({ "userIds": [] }));
    let _: AdminGroupRatingsPatch =
        round_trip(json!({ "bannedRatings": [{ "organization": "ESRB", "rating": "M" }] }));
    assert!(
        serde_json::from_value::<AdminGroupRatingsPatch>(
            json!({ "bannedRatings": [{ "organization": "unknown", "rating": "M" }] })
        )
        .is_err()
    );
}

#[test]
fn import_game_projects_library_identity_and_home_retains_redacted_sources() {
    let mut library = source();
    library["fsStats"] =
        json!({ "freeSpace": "9007199254740993", "totalSpace": "18446744073709551615" });
    let games: AdminImportGames = serde_json::from_value(json!({
        "unimportedGames": [{ "game": "path", "library": library.clone() }]
    }))
    .unwrap();
    let projected = json!({ "unimportedGames": [{ "game": "path", "library": {
        "id": "source", "name": "Library", "backend": "Filesystem" } }] });
    assert_eq!(serde_json::to_value(&games).unwrap(), projected);
    let _: AdminImportGames = round_trip(projected);
    assert!(!AdminImportGameEntry::decl(&ts_rs::Config::new()).contains("WorkingLibrarySource"));
    let home: AdminHome = round_trip(json!({ "gameCount": 3, "version": "version", "userStats": {
        "activeSessions": 1, "userCount": 2 }, "sources": [library] }));
    for debug in [format!("{games:?}"), format!("{home:?}")] {
        assert!(debug.contains("[redacted]") && !debug.contains("secret-marker"));
    }
    let base = json!({ "library": "source", "path": "path", "type": "Game" });
    let _: AdminImportGame = round_trip(base.clone());
    let mut metadata = base;
    metadata["metadata"] = json!({ "id": "provider-game", "sourceId": "provider", "name": "Game" });
    let _: AdminImportGame = round_trip(metadata.clone());
    metadata["metadata"] = Value::Null;
    assert!(serde_json::from_value::<AdminImportGame>(metadata).is_err());
    let _: AdminImportTask = round_trip(json!({ "taskId": "task" }));
}

#[test]
fn import_version_defaults_are_absent_and_explicit_null_is_refused() {
    let base = json!({ "id": "game", "version": selected_version(), "launches": [], "setups": [] });
    let _: AdminImportVersion = round_trip(base.clone());
    let mut full = base.clone();
    full["displayName"] = json!("Release");
    full["onlySetup"] = json!(false);
    full["delta"] = json!(true);
    full["requiredContent"] = json!(["dependency"]);
    full["launches"] = json!([{ "platform": "Linux", "name": "Play", "launch": "game", "umuId": "umu", "emulatorId": "emulator", "suggestions": [] }]);
    full["setups"] = json!([{ "platform": "Windows", "launch": "setup" }]);
    let _: AdminImportVersion = round_trip(full);
    for field in ["displayName", "onlySetup", "delta", "requiredContent"] {
        let mut invalid = base.clone();
        invalid[field] = Value::Null;
        assert!(
            serde_json::from_value::<AdminImportVersion>(invalid).is_err(),
            "{field}"
        );
    }
    let _: AdminMassVersionImport = round_trip(
        json!({ "versions": [{ "id": "game", "version": selected_version() },
        { "id": "game", "version": selected_version(), "setupMode": false, "displayName": "Release" }] }),
    );
    let _: AdminMassVersionGames = round_trip(
        json!([{ "id": "game", "name": "Game", "icon": "icon", "versions": [selected_version()] }]),
    );
    assert!(
        serde_json::from_value::<AdminMassVersionGame>(
            json!({ "id": "game", "name": "Game", "icon": "icon" })
        )
        .is_err()
    );
    let _: AdminImportVersions =
        round_trip(json!({ "versions": [selected_version()], "type": "Emulator" }));
}

#[test]
fn search_and_preload_queries_and_discriminated_results_round_trip() {
    for text in ["", "Game"] {
        let query: AdminImportSearchQuery = round_trip(json!({ "q": text }));
        assert_eq!(query.is_valid(), !text.is_empty());
        let id: AdminImportVersionQuery = round_trip(json!({ "id": text }));
        assert_eq!(id.is_valid(), !text.is_empty());
    }
    let _: AdminGameSearchQuery = round_trip(json!({ "q": "" }));
    let _: AdminGameSearchQuery = round_trip(json!({ "q": "Game", "type": "Dependency" }));
    let hit =
        json!({ "id": "game", "name": "Game", "icon": "icon", "description": "", "year": 2026 });
    let _: AdminGameSearchResults = round_trip(json!([hit.clone()]));
    let mut metadata = hit;
    metadata["sourceId"] = json!("provider");
    metadata["sourceName"] = json!("Provider");
    metadata["fuzzy"] = json!(0.75);
    let _: AdminImportSearchResults = round_trip(json!([metadata]));
    let _: AdminVersionPreloadQuery =
        round_trip(json!({ "id": "game", "type": "local", "version": "release" }));
    let native =
        json!({ "type": "platform", "filename": "game", "match": 1.0, "platform": "Linux" });
    let emulator = json!({ "type": "emulator", "filename": "game", "match": 0.5, "platform": "Windows",
        "emulatorId": "emulator", "icon": "icon", "gameName": "Emulator", "versionName": "Release", "launchName": "Play" });
    let _: AdminVersionPreload = round_trip(json!([native, emulator]));
    assert!(serde_json::from_value::<AdminVersionGuess>(json!({ "type": "unknown" })).is_err());
}

#[test]
fn settings_sections_are_optional_but_the_logo_is_required_and_nullable() {
    let _: AdminSettingsPatch = round_trip(json!({}));
    for logo in [Value::Null, json!("logo")] {
        let _: AdminSettingsPatch = round_trip(
            json!({ "generalSettings": { "serverName": "Server", "mLogoObjectId": logo },
            "store": { "showGamePanelTextDecoration": false } }),
        );
    }
    for invalid in [
        json!({ "store": null }),
        json!({ "generalSettings": null }),
        json!({ "generalSettings": { "serverName": "Server" } }),
        json!({ "store": {} }),
    ] {
        assert!(serde_json::from_value::<AdminSettingsPatch>(invalid).is_err());
    }
    let _: AdminSettingsDummyData = round_trip(json!({ "game": null }));
    let _: AdminSettingsDummyData = round_trip(json!({ "game": game() }));
    let _: AdminSettingsLogo = round_trip(json!({ "id": "logo" }));
}

#[test]
fn a_task_shows_its_state_its_error_and_a_part_of_its_log() {
    let task = |state: &str, error: Value| {
        json!({
            "id": "task", "name": "Task", "taskGroup": "cleanup:objects", "state": state,
            "progress": 0, "error": error, "more": false, "log": [
                { "line": 1, "time": "2026-01-02T03:04:05.678Z", "level": "info", "message": "x" }
            ],
        })
    };
    for (state, expected) in [
        ("waiting", AdminTaskState::Waiting),
        ("running", AdminTaskState::Running),
        ("succeeded", AdminTaskState::Succeeded),
        ("failed", AdminTaskState::Failed),
    ] {
        let detail: AdminTaskDetail = round_trip(task(state, Value::Null));
        assert_eq!((detail.state, detail.error), (expected, None));
    }
    let held_back = json!({ "code": "cleanup_held_back", "title": "Title", "description": "Text" });
    let detail: AdminTaskDetail = round_trip(task("failed", held_back));
    assert_eq!(detail.error.unwrap().code, "cleanup_held_back");

    // An error that is left out is no task without an error.
    let mut incomplete = task("failed", Value::Null);
    incomplete.as_object_mut().unwrap().remove("error");
    assert!(serde_json::from_value::<AdminTaskDetail>(incomplete).is_err());
    assert!(serde_json::from_value::<AdminTaskDetail>(task("Failed", Value::Null)).is_err());

    let _: AdminTaskQuery = round_trip(json!({}));
    let _: AdminTaskQuery = round_trip(json!({ "after": "500" }));
}

#[test]
fn task_history_redacts_nullable_json_and_uses_distinct_start_answers() {
    for error in [Value::Null, json!({ "credential": "secret-marker" })] {
        let history = json!({ "id": "task", "name": "Task", "actions": ["secret-action-marker"], "error": error, "success": false });
        let tasks: AdminTasks = round_trip(
            json!({ "runningTasks": ["task"], "historicalTasks": [history], "dailyTasks": ["cleanup:sessions"],
            "weeklyTasks": ["cleanup:objects"], "other": ["import:check-integrity"] }),
        );
        let debug = format!("{tasks:?}");
        assert!(
            debug.contains("[redacted]")
                && !debug.contains("secret-marker")
                && !debug.contains("secret-action-marker")
        );
    }
    let _: AdminTaskStart = round_trip(json!({ "taskGroup": "check:update" }));
    let _: AdminTaskStart =
        round_trip(json!({ "taskGroup": "cleanup:objects", "ignoreLimit": true }));
    let _: AdminTaskStarted = round_trip(json!({ "id": "task" }));
    assert!(serde_json::from_value::<AdminTaskStart>(json!({ "taskGroup": "unknown" })).is_err());
    let _: AdminAccess = round_trip(json!(false));
    let _: AdminAccess = round_trip(json!(true));
    let _: AdminServices = round_trip(json!([{ "name": "service", "healthy": true }]));
}

#[test]
fn logo_multipart_descriptor_redacts_bytes_and_new_dtos_are_export_roots() {
    let form = AdminSettingsLogoForm {
        files: vec![super::admin_game::AdminUploadFile {
            name: Some("arbitrary".into()),
            filename: "logo.png".into(),
            content: super::object::BinaryUpload {
                bytes: b"secret-marker".to_vec(),
            },
        }],
    };
    assert!(format!("{form:?}").contains("[redacted]"));
    assert!(!format!("{form:?}").contains("secret-marker"));
    let config = ts_rs::Config::new();
    assert!(AdminSettingsLogoForm::decl(&config).contains("files:"));
    assert!(AdminSettingsPatch::decl(&config).contains("generalSettings?: GeneralSettings"));
    assert!(AdminImportVersion::decl(&config).contains("onlySetup?: boolean"));
    let guesses = AdminVersionGuess::decl(&config);
    assert!(guesses.contains("emulatorId:") && guesses.contains("match:"));
    let roots = crate::export::root_names();
    for name in [
        "AdminDepots",
        "DepotManifest",
        "AdminGroupParams",
        "AdminGroupDetail",
        "AdminGroupMembers",
        "AdminImportGame",
        "AdminVersionPreload",
        "AdminSettingsLogoForm",
        "AdminHome",
        "AdminServices",
        "AdminTasks",
        "TaskGroup",
        "DepotManifestVersion",
    ] {
        assert!(roots.iter().any(|root| root == name), "{name}");
    }
}
