// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use serde_json::json;

use super::admin_company::*;
use super::admin_game::*;
use super::admin_library::*;
use super::admin_tags::*;
use super::catalog_tests::{company, game};
use super::tests::round_trip;
use crate::TS;
use crate::tri::Tri;

const DATE: &str = "2026-01-01T00:00:00.000Z";

#[test]
fn admin_scalar_patches_keep_optional_fields_and_wire_names() {
    let _: AdminCompanyPatch = round_trip(json!({}));
    let mut patch = company();
    patch.as_object_mut().unwrap().remove("id");
    let _: AdminCompanyPatch = round_trip(patch);
    assert!(
        serde_json::from_value::<AdminCompanyPatch>(json!({ "metadataSource": "other" })).is_err()
    );
    for value in [json!({ "mName": null }), json!({ "metadataSource": null })] {
        assert!(serde_json::from_value::<AdminCompanyPatch>(value).is_err());
    }
    let config = ts_rs::Config::new();
    let declaration = AdminCompanyPatch::decl(&config);
    assert!(declaration.contains("mName?: string"));
    assert!(!declaration.contains("| null"));
}

#[test]
fn a_game_names_what_it_lacks() {
    let bare = json!({ "id": "game", "name": "Game", "shortDescription": "", "description": "",
        "released": null, "featured": false, "cover": null, "banner": null, "images": [],
        "sourceId": "source", "sourceName": "Games", "folder": "Game", "added": DATE });
    let _: AdminGame = round_trip(bare.clone());
    let mut full = bare;
    full["released"] = json!("2004-11-16");
    full["cover"] = json!("cover");
    full["images"] = json!(["second", "first"]);
    let _: AdminGame = round_trip(full);
}

#[test]
fn a_change_of_a_game_tells_a_missing_field_from_an_empty_one() {
    let patch: AdminGamePatch = round_trip(json!({}));
    assert_eq!((patch.name, patch.released), (None, Tri::Missing));
    let patch: AdminGamePatch = round_trip(json!({ "released": null, "description": "" }));
    assert_eq!(patch.released, Tri::Clear);
    assert_eq!(patch.description.as_deref(), Some(""));
    let _: AdminGamePatch = round_trip(json!({ "name": "Game", "shortDescription": "Short",
        "released": "2004-11-16", "featured": true }));
    let _: AdminGamePatch = round_trip(json!({ "cover": "one", "banner": null, "images": [] }));
    let _: AdminGameImage = round_trip(json!({ "id": "one" }));
    for refused in [
        json!({ "name": null }),
        json!({ "description": null }),
        json!({ "featured": null }),
        json!({ "featured": "true" }),
        json!({ "released": 2004 }),
        json!({ "images": null }),
    ] {
        assert!(serde_json::from_value::<AdminGamePatch>(refused).is_err());
    }
    let declaration = AdminGamePatch::decl(&ts_rs::Config::new());
    assert!(declaration.contains("name?: string,"));
    assert!(declaration.contains("released?: string | null"));
}

#[test]
fn admin_game_write_shapes_round_trip_without_extra_relations() {
    let _: AdminAgeRatingsPatch =
        round_trip(json!({ "ageRatings": [{ "organization": "PEGI", "rating": "12" }] }));
    let _: AdminAgeRatings = round_trip(json!([{ "id": "rating", "gameId": "game",
        "organization": "PEGI", "rating": "12", "ratingCoverUrl": null }]));
    let _: AdminGameTagsPatch = round_trip(json!({ "tags": [] }));
    let _: AdminVersionOrder = round_trip(json!({ "versions": ["version"] }));
    let _: AdminVersionIds = round_trip(json!(["version"]));
    let _: AdminVersionDelete = round_trip(json!({ "version": "version" }));
    let _: AdminVersionList = round_trip(json!([{ "versionId": "version", "displayName": null,
        "versionPath": null, "launches": [{ "launchId": "launch", "command": "game",
            "name": "Play", "platform": "macOS" }] }]));
    assert!(
        serde_json::from_value::<AdminAgeRatingsPatch>(json!({ "ageRatings": [{
        "organization": "other", "rating": "12" }] }))
        .is_err()
    );
}

#[test]
fn admin_company_projections_and_relationship_requests_round_trip() {
    let _: AdminCompanyList = round_trip(json!([company()]));
    let _: AdminCompanyCreate = round_trip(json!({ "name": "", "description": "", "website": "" }));
    let mut detail = company();
    detail["developed"] = json!(["game"]);
    detail["published"] = json!([]);
    let _: AdminCompanyResponse = round_trip(json!({ "company": detail, "games": [game()] }));
    let request: AdminCompanyGameCreate =
        round_trip(json!({ "id": "game", "developed": true, "published": false }));
    assert!(request.is_valid());
    assert!(
        !AdminCompanyGameCreate {
            id: "game".into(),
            developed: false,
            published: false
        }
        .is_valid()
    );
    let _: AdminCompanyGamePatch =
        round_trip(json!({ "id": "game", "action": "published", "enabled": false }));
    let _: AdminCompanyGameDelete = round_trip(json!({ "id": "game" }));
    let mut connected = game();
    connected["developers"] = json!([{ "id": "company" }]);
    connected["publishers"] = json!([]);
    let _: AdminCompanyGame = round_trip(connected);
    let _: AdminCompanyImage = round_trip(json!({ "id": "object" }));
}

#[test]
fn the_window_of_the_library_list_has_a_default_and_a_limit() {
    let empty: AdminLibraryQuery = round_trip(json!({}));
    assert_eq!(empty.window(), Ok((0, 50)));
    let query: AdminLibraryQuery = round_trip(json!({ "query": "Game", "skip": "2", "limit": "80",
        "sort": "name", "order": "asc" }));
    assert_eq!(query.window(), Ok((2, 50)));
    let query: AdminLibraryQuery = round_trip(json!({ "limit": "0" }));
    assert_eq!(query.window(), Ok((0, 0)));
    let query: AdminLibraryQuery = round_trip(json!({ "skip": "0002", "limit": "0050" }));
    assert_eq!(query.window(), Ok((2, 50)));
    for invalid in [
        "",
        "+1",
        "-1",
        "1.5",
        "12junk",
        "4294967296",
        " 1",
        "1 ",
        "\u{ff11}",
        "1e2",
    ] {
        for field in ["skip", "limit"] {
            let query: AdminLibraryQuery =
                serde_json::from_value(json!({ (field): invalid })).unwrap();
            assert!(query.window().is_err(), "{field} {invalid}");
        }
    }
}

#[test]
fn a_library_source_names_its_folder_and_its_games() {
    let source = json!({ "id": "library", "name": "Library", "folder": "/library", "games": 3 });
    let _: LibrarySourceList = round_trip(json!({
        "libraryDir": "/library", "uid": 10001, "gid": 10001, "sources": [source.clone()]
    }));
    let _: LibrarySourceCreate = round_trip(json!({ "name": "Library", "folder": "/library" }));
    let _: LibrarySourcePatch =
        round_trip(json!({ "id": "library", "name": "Library", "folder": "/library" }));
    let _: LibrarySourceSaved = round_trip(json!({ "status": "saved", "source": source }));
    for by in ["source", "removedSource", "game", "innerSource"] {
        let _: LibrarySourceSaved =
            round_trip(json!({ "status": "inUse", "by": by, "name": "Library" }));
    }
}

#[test]
fn the_folders_of_a_source_come_with_its_state() {
    for state in [
        "ready",
        "empty",
        "notFound",
        "notReadable",
        "noAnswer",
        "outside",
    ] {
        let _: LibrarySourceFolders = round_trip(json!({
            "state": state,
            "folders": [{ "folder": "Half_Life", "name": "Half Life", "removed": false }],
            "missing": [{ "id": "game", "name": "Portal", "folder": "Portal" }],
            "skipped": 2, "names": ["Portal"]
        }));
    }
    let unknown =
        json!({ "state": "other", "folders": [], "missing": [], "skipped": 0, "names": [] });
    assert!(serde_json::from_value::<LibrarySourceFolders>(unknown).is_err());
}

#[test]
fn folders_become_games_and_each_has_an_outcome() {
    let _: LibraryGamesAdd = round_trip(json!({
        "folder": "/library", "games": [{ "folder": "Half_Life", "name": "Half Life" }]
    }));
    let _: LibraryGamesAdded = round_trip(json!({
        "status": "added", "outcomes": ["added", "restored", "alreadyThere", "notFound"]
    }));
    let _: LibraryGamesAdded = round_trip(json!({ "status": "sourceChanged" }));
}

#[test]
fn a_listed_game_names_its_source_and_its_folder() {
    let _: AdminLibraryResponse = round_trip(json!({ "count": 1, "results": [{
        "id": "game", "name": "Half Life", "sourceId": "library", "sourceName": "Library",
        "folder": "Half_Life", "added": DATE
    }] }));
    for sort in ["name", "added"] {
        let _: AdminLibraryQuery =
            round_trip(json!({ "query": "half", "source": "library", "sort": sort }));
    }
}

#[test]
fn admin_path_ids_and_tag_create_validate_the_wire_types() {
    for id in ["", "opaque-id"] {
        let company: AdminCompanyParams = round_trip(json!({ "id": id }));
        let tag: AdminTagParams = round_trip(json!({ "id": id }));
        assert_eq!(company.is_valid(), !id.is_empty());
        assert_eq!(tag.is_valid(), !id.is_empty());
    }
    let _: AdminTagCreate = round_trip(json!({ "name": "" }));
}

#[test]
fn multipart_descriptors_export_fields_and_redact_file_bytes() {
    use super::object::BinaryUpload;
    let file = BinaryUpload {
        bytes: b"secret-file-marker".to_vec(),
    };
    let files = vec![AdminUploadFile {
        name: Some("arbitrary.png".into()),
        filename: "arbitrary.png".into(),
        content: file,
    }];
    let company = AdminCompanyImageForm { files };
    let debug = format!("{company:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("secret-file-marker"));
    let config = ts_rs::Config::new();
    assert!(AdminCompanyImageForm::decl(&config).contains("files:"));
    for name in [
        "AdminGame",
        "AdminCompanyResponse",
        "LibrarySource",
        "AdminLibraryResponse",
        "AdminCompanyImageForm",
    ] {
        assert!(crate::export::root_names().iter().any(|root| root == name));
    }
}
