// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use serde_json::{Value, json};

use super::news::*;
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
fn news_queries_leave_out_what_is_absent_and_refuse_null() {
    let empty: NewsQuery = round_trip(json!({}));
    assert_eq!((empty.limit, empty.skip), (None, None));
    let _: NewsQuery = round_trip(json!({ "limit": "25", "skip": "10" }));
    for field in ["limit", "skip"] {
        let mut invalid = json!({});
        invalid[field] = Value::Null;
        assert!(
            serde_json::from_value::<NewsQuery>(invalid).is_err(),
            "{field}"
        );
    }
}

#[test]
fn a_new_article_names_every_field() {
    let article = json!({
        "title": "Title", "description": "Summary", "content": "Markdown", "tags": ["Release"],
        "imageObjectId": null
    });
    let _: NewsCreate = round_trip(article.clone());
    let mut with_picture = article.clone();
    with_picture["imageObjectId"] = json!("picture");
    let _: NewsCreate = round_trip(with_picture);
    for field in ["title", "description", "content", "tags", "imageObjectId"] {
        let mut incomplete = article.clone();
        incomplete.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<NewsCreate>(incomplete).is_err(),
            "{field}"
        );
    }
    let mut encoded = article;
    encoded["tags"] = json!("[\"Release\"]");
    assert!(serde_json::from_value::<NewsCreate>(encoded).is_err());
}

#[test]
fn an_article_is_read_and_deleted_by_its_id() {
    let path: NewsParams = round_trip(json!({ "id": "article" }));
    assert!(path.is_valid());
    assert!(!NewsParams { id: String::new() }.is_valid());
    let removed: NewsDeleted = round_trip(json!({ "success": true }));
    assert!(removed.success);
}

#[test]
fn an_uploaded_picture_answers_with_its_id_alone() {
    let picture: NewsImage = round_trip(json!({ "id": "picture" }));
    assert_eq!(picture.id, "picture");
    assert!(serde_json::from_value::<NewsImage>(json!({})).is_err());
    assert!(serde_json::from_value::<NewsImage>(json!({ "id": null })).is_err());
}

#[test]
fn news_shapes_are_exported() {
    let config = ts_rs::Config::new();
    assert!(NewsCreate::decl(&config).contains("tags: Array<string>"));
    let roots = crate::export::root_names();
    for name in [
        "NewsParams",
        "NewsQuery",
        "NewsArticle",
        "NewsList",
        "NewsCreate",
        "NewsImage",
        "NewsDeleted",
    ] {
        assert!(roots.iter().any(|root| root == name), "{name}");
    }
}
