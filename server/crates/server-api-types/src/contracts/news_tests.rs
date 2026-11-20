// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use serde_json::{Value, json};

use super::news::*;
use super::notifications::*;
use super::tests::round_trip;
use crate::TS;

const DATE: &str = "2026-01-01T00:00:00.000Z";

fn article() -> Value {
    json!({
        "id": "article", "title": "Title", "description": "Summary", "content": "Markdown",
        "imageObjectId": null, "publishedAt": DATE, "authorId": null, "author": null,
        "tags": [{ "id": "tag", "name": "Release" }]
    })
}

fn notification() -> Value {
    json!({
        "id": "notification", "nonce": null, "userId": "account", "created": DATE,
        "acls": ["user:news:read"], "title": "Title", "description": "Description",
        "actions": ["stored-action"], "read": false
    })
}

#[test]
fn news_articles_preserve_loaded_relations_and_required_nulls() {
    let _: NewsArticle = round_trip(article());
    let _: NewsList = round_trip(json!([article()]));
    let _: NewsList = round_trip(json!([]));
    let mut owned = article();
    owned["authorId"] = json!("account");
    owned["author"] = json!({ "id": "account", "displayName": "Reader" });
    owned["imageObjectId"] = json!("cover");
    let _: NewsArticle = round_trip(owned);
    for key in ["author", "authorId", "imageObjectId"] {
        let mut missing = article();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<NewsArticle>(missing).is_err(),
            "{key}"
        );
    }
    for date in [json!(0), json!("2026-01-01T00:00:00Z")] {
        let mut invalid = article();
        invalid["publishedAt"] = date;
        assert!(serde_json::from_value::<NewsArticle>(invalid).is_err());
    }
}

#[test]
fn news_queries_keep_arrays_and_distinguish_absence_from_null() {
    let empty: NewsQuery = round_trip(json!({}));
    assert!(empty.tags.is_none());
    let full: NewsQuery = round_trip(json!({
        "limit": "25", "skip": "10", "order": "asc", "tags": ["Release", "Update"],
        "search": "new"
    }));
    assert_eq!(full.tags.unwrap().len(), 2);
    let normalized: NewsQuery =
        serde_json::from_value(json!({ "tags": [], "search": "" })).unwrap();
    assert!(normalized.tags.is_none());
    assert_eq!(
        serde_json::to_value(&normalized).unwrap(),
        json!({ "search": "" })
    );
    let mut manually_empty = normalized;
    manually_empty.tags = Some(Vec::new());
    assert_eq!(
        serde_json::to_value(manually_empty).unwrap(),
        json!({ "search": "" })
    );
    for field in ["limit", "skip", "order", "tags", "search"] {
        let mut invalid = json!({});
        invalid[field] = Value::Null;
        assert!(
            serde_json::from_value::<NewsQuery>(invalid).is_err(),
            "{field}"
        );
    }
    for invalid in [
        json!({ "tags": "Release" }),
        json!({ "tags": [1] }),
        json!({ "order": "other" }),
    ] {
        assert!(serde_json::from_value::<NewsQuery>(invalid).is_err());
    }
}

#[test]
fn news_paging_keeps_defaults_without_parse_int_coercion() {
    let query = |value| serde_json::from_value::<NewsQuery>(value).unwrap();
    assert_eq!(query(json!({})).window().unwrap(), (0, 10));
    assert_eq!(
        query(json!({ "limit": "0", "skip": "0" }))
            .window()
            .unwrap(),
        (0, 10)
    );
    assert_eq!(
        query(json!({ "limit": "100", "skip": "20" }))
            .window()
            .unwrap(),
        (20, 100)
    );
    for field in ["limit", "skip"] {
        for value in ["", "-1", "1junk", " 1", "4294967296"] {
            let mut invalid = json!({});
            invalid[field] = json!(value);
            assert!(query(invalid).window().is_err(), "{field} {value}");
        }
    }
}

#[test]
fn news_multipart_and_path_shapes_are_exported_without_json_files() {
    use super::admin_game::AdminUploadFile;
    use super::object::BinaryUpload;

    let config = ts_rs::Config::new();
    let form = NewsCreateForm::decl(&config);
    assert!(form.contains("tags?: string"), "{form}");
    assert!(form.contains("AdminUploadFile"), "{form}");
    let upload = NewsCreateForm {
        title: String::new(),
        description: String::new(),
        content: String::new(),
        tags: None,
        files: vec![AdminUploadFile {
            name: Some("image".into()),
            filename: "cover.png".into(),
            content: BinaryUpload {
                bytes: b"secret-file-marker".to_vec(),
            },
        }],
    };
    let debug = format!("{upload:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("secret-file-marker"));
    for name in [
        "NewsParams",
        "NewsQuery",
        "NewsArticle",
        "NewsList",
        "NewsCreateForm",
        "NewsDeleted",
        "NotificationParams",
        "Notification",
        "NotificationList",
    ] {
        assert!(
            crate::export::root_names().iter().any(|root| root == name),
            "{name}"
        );
    }
    let path: NewsParams = round_trip(json!({ "id": "article" }));
    assert!(path.is_valid());
    assert!(!NewsParams { id: String::new() }.is_valid());
    let removed: NewsDeleted = round_trip(json!({ "success": true }));
    assert!(removed.success);
}

#[test]
fn notifications_keep_scalar_columns_nullable_nonce_and_string_actions() {
    let _: Notification = round_trip(notification());
    let _: NotificationList = round_trip(json!([notification()]));
    let _: NotificationList = round_trip(json!([]));
    let mut read = notification();
    read["nonce"] = json!("nonce");
    read["read"] = json!(true);
    let _: Notification = round_trip(read);
    let mut missing = notification();
    missing.as_object_mut().unwrap().remove("nonce");
    assert!(serde_json::from_value::<Notification>(missing).is_err());
    for (field, value) in [
        ("actions", json!([{}])),
        ("created", json!(42)),
        ("read", Value::Null),
    ] {
        let mut invalid = notification();
        invalid[field] = value;
        assert!(
            serde_json::from_value::<Notification>(invalid).is_err(),
            "{field}"
        );
    }
    let params: NotificationParams = round_trip(json!({ "id": "notification" }));
    assert!(params.is_valid());
    assert!(!NotificationParams { id: String::new() }.is_valid());
}

#[test]
fn notification_debug_redacts_content_including_nested_lists() {
    let mut value = notification();
    for field in ["nonce", "title", "description"] {
        value[field] = json!("secret-marker");
    }
    value["actions"] = json!(["secret-marker"]);
    let list: NotificationList = round_trip(json!([value]));
    let debug = format!("{list:?}");
    assert!(debug.contains("[redacted]"));
    assert!(!debug.contains("secret-marker"));
}
