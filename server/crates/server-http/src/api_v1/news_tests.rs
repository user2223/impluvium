// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The news over HTTP.

use std::sync::Mutex;

use super::*;
use crate::registry::{Csrf, ParamType};
use serde_json::{Value, json};
use server_domain::policy::{Decision, SessionKind};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::library::ListWindow;
use server_domain::ports::news::{
    Article, ArticleField, ArticleTag, ArticleText, News, PublishError,
};
use server_domain::ports::objects::ObjectError;
use server_domain::principal::Device;
use server_domain::record_id::{ArticleId, NewsTagId, ObjectId, UserId};

/// Method, path, right, request shape, request body, response shape.
type ExpectedNews = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
);

const NEWS_ROUTES: [ExpectedNews; 5] = [
    ("GET", "/api/v1/news", "news:read", None, "none", "NewsList"),
    (
        "GET",
        "/api/v1/news/{id}",
        "news:read",
        None,
        "none",
        "NewsArticle",
    ),
    (
        "POST",
        "/api/v1/admin/news",
        "news:create",
        Some("NewsCreate"),
        "json",
        "NewsArticle",
    ),
    (
        "POST",
        "/api/v1/admin/news/image",
        "news:create",
        Some("BinaryUpload"),
        "binary",
        "NewsImage",
    ),
    (
        "DELETE",
        "/api/v1/admin/news/{id}",
        "news:delete",
        None,
        "none",
        "NewsDeleted",
    ),
];

const ARTICLE: &str = "90000000-0000-0000-0000-000000000001";
const TAG: &str = "91000000-0000-0000-0000-000000000001";
const PICTURE: &str = "80000000-0000-0000-0000-000000000001";
const WRITER: &str = "10000000-0000-0000-0000-000000000001";
const BYTES: &[u8] = b"the bytes of a picture";

/// Answers with what a test puts there and remembers what arrived.
#[derive(Default)]
struct FakeNews {
    away: bool,
    refused: Option<PublishError>,
    upload: Option<ObjectError>,
    windows: Mutex<Vec<(u32, u32)>>,
    published: Mutex<Vec<ArticleText>>,
    deleted: Mutex<Vec<ArticleId>>,
}

fn article(text: ArticleText) -> Article {
    Article {
        id: ArticleId::parse(ARTICLE).unwrap(),
        title: text.title,
        description: text.description,
        content: text.content,
        tags: vec![ArticleTag {
            id: NewsTagId::parse(TAG).unwrap(),
            name: "Release".into(),
        }],
        image: text.image,
        published_at: 1_767_225_600_123_456,
        author: None,
    }
}

fn text() -> ArticleText {
    ArticleText {
        title: "Title".into(),
        description: "Summary".into(),
        content: "Markdown".into(),
        tags: vec!["Release".into()],
        image: ObjectId::parse(PICTURE),
    }
}

impl News for FakeNews {
    fn articles(&self, window: ListWindow) -> BoxFuture<'_, Result<Vec<Article>, StoreError>> {
        let asked = (window.skip(), window.take());
        self.windows.lock().unwrap().push(asked);
        Box::pin(async {
            if self.away {
                return Err(StoreError::Unavailable);
            }
            let owned = Article {
                author: Some((UserId::parse(WRITER).unwrap(), "Writer".into())),
                image: None,
                ..article(text())
            };
            Ok(vec![article(text()), owned])
        })
    }

    fn article(&self, id: ArticleId) -> BoxFuture<'_, Result<Option<Article>, StoreError>> {
        Box::pin(async move {
            if self.away {
                return Err(StoreError::Unavailable);
            }
            Ok((id.to_string() == ARTICLE).then(|| article(text())))
        })
    }

    fn publish(
        &self,
        text: ArticleText,
        by: Actor,
    ) -> BoxFuture<'_, Result<Article, PublishError>> {
        assert_eq!(by.address, std::net::IpAddr::from([192, 0, 2, 1]));
        self.published.lock().unwrap().push(text.clone());
        let answer = self.refused.map_or_else(|| Ok(article(text)), Err);
        Box::pin(async { answer })
    }

    fn delete(&self, id: ArticleId, _: Actor) -> BoxFuture<'_, Result<(), StoreError>> {
        self.deleted.lock().unwrap().push(id);
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(())
        };
        Box::pin(async move { answer })
    }

    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        assert_eq!(picture, BYTES);
        let answer = self
            .upload
            .map_or_else(|| Ok(ObjectId::parse(PICTURE).unwrap()), Err);
        Box::pin(async move { answer })
    }
}

fn app(news: &Arc<FakeNews>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    let registry = built_with(&Services {
        news: Arc::clone(news) as Arc<dyn News>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn submit(app: &Router, path: &str, media_type: &str, body: Vec<u8>) -> Reply {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN)
        .header("cookie", cookie("admin").1)
        .header("content-type", media_type);
    receive(app, request.body(Body::from(body)).unwrap())
}

fn publish(app: &Router, body: &Value) -> Reply {
    let body = body.to_string().into_bytes();
    submit(app, "/api/v1/admin/news", "application/json", body)
}

fn parsed(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap()
}

fn shown() -> Value {
    json!({
        "id": ARTICLE, "title": "Title", "description": "Summary", "content": "Markdown",
        "imageObjectId": PICTURE, "publishedAt": "2026-01-01T00:00:00.123Z", "authorId": null,
        "author": null, "tags": [{ "id": TAG, "name": "Release" }],
    })
}

fn written() -> Value {
    json!({
        "title": "Title", "description": "Summary", "content": "Markdown", "tags": ["Release"],
        "imageObjectId": PICTURE,
    })
}

#[test]
fn news_are_read_in_parts_of_ten_and_at_most_fifty() {
    let news = Arc::new(FakeNews::default());
    let app = app(&news);
    let read = |query: &str| {
        let path = format!("/api/v1/news{query}");
        call(&app, "GET", &path, Some(cookie("user")))
    };
    let reply = read("");
    let mut owned = shown();
    owned["author"] = json!({ "id": WRITER, "displayName": "Writer" });
    owned["authorId"] = json!(WRITER);
    owned["imageObjectId"] = Value::Null;
    assert_eq!(
        (reply.status, parsed(&reply)),
        (StatusCode::OK, json!([shown(), owned]))
    );
    for query in ["?limit=0&skip=10", "?limit=20&skip=30", "?limit=51"] {
        assert_eq!(read(query).status, StatusCode::OK, "{query}");
    }
    let windows = news.windows.lock().unwrap().split_off(0);
    assert_eq!(windows, [(0, 10), (10, 10), (30, 20), (0, 50)]);
    for query in ["?limit=ten", "?skip=-1", "?skip=4294967296", "?limit="] {
        let reply = read(query);
        assert_eq!(
            (reply.status.as_u16(), reply.code()),
            (400, "invalid_query".into()),
            "{query}"
        );
    }
    assert!(news.windows.lock().unwrap().is_empty());
}

#[test]
fn an_article_has_its_own_address() {
    let app_with = |away| {
        app(&Arc::new(FakeNews {
            away,
            ..FakeNews::default()
        }))
    };
    let read = |app: &Router, id: &str| {
        call(
            app,
            "GET",
            &format!("/api/v1/news/{id}"),
            Some(cookie("user")),
        )
    };
    let app = app_with(false);
    let reply = read(&app, ARTICLE);
    assert_eq!((reply.status, parsed(&reply)), (StatusCode::OK, shown()));
    for id in [ID, "no-id"] {
        assert_eq!(read(&app, id).code(), "not_found", "{id}");
    }
    let away = app_with(true);
    assert_eq!(read(&away, ARTICLE).code(), "not_ready");
    assert_eq!(
        call(&away, "GET", "/api/v1/news", Some(cookie("user"))).code(),
        "not_ready"
    );
}

#[test]
fn an_administrator_publishes_an_article_with_and_without_a_picture() {
    let news = Arc::new(FakeNews::default());
    let app = app(&news);
    let reply = publish(&app, &written());
    assert_eq!((reply.status, parsed(&reply)), (StatusCode::OK, shown()));
    let mut plain = written();
    plain["imageObjectId"] = Value::Null;
    assert_eq!(parsed(&publish(&app, &plain))["imageObjectId"], Value::Null);
    let without = ArticleText {
        image: None,
        ..text()
    };
    assert_eq!(*news.published.lock().unwrap(), [text(), without]);

    let mut unusable = written();
    unusable["imageObjectId"] = json!("no-id");
    let reply = publish(&app, &unusable);
    assert_eq!(
        parsed(&reply)["fields"],
        json!([{ "field": "imageObjectId", "code": "invalid" }])
    );
    assert_eq!(news.published.lock().unwrap().len(), 2);
}

#[test]
fn a_refused_article_names_the_field_and_the_reason() {
    use ArticleField::{Content, Description, Image, Tags, Title};
    use PublishError::{Invalid, OwnPicture, Unavailable};
    for (error, status, field, code) in [
        (Invalid(Title), 400, "title", "invalid"),
        (Invalid(Description), 400, "description", "invalid"),
        (Invalid(Tags), 400, "tags", "invalid"),
        (Invalid(Image), 400, "imageObjectId", "invalid"),
        (OwnPicture(Content), 400, "content", "own_picture"),
        (Unavailable, 503, "", ""),
    ] {
        let news = FakeNews {
            refused: Some(error),
            ..FakeNews::default()
        };
        let reply = publish(&app(&Arc::new(news)), &written());
        assert_eq!(reply.status.as_u16(), status, "{error:?}");
        let expected = if status == 400 {
            json!([{ "field": field, "code": code }])
        } else {
            Value::Null
        };
        assert_eq!(parsed(&reply)["fields"], expected);
    }
}

#[test]
fn the_picture_of_an_article_is_uploaded_as_plain_bytes() {
    let upload = |refused| {
        let news = FakeNews {
            upload: refused,
            ..FakeNews::default()
        };
        let app = app(&Arc::new(news));
        submit(
            &app,
            "/api/v1/admin/news/image",
            "image/png",
            BYTES.to_vec(),
        )
    };
    assert_eq!(parsed(&upload(None)), json!({ "id": PICTURE }));
    for (error, status) in [
        (ObjectError::UnsupportedFormat, 415),
        (ObjectError::TooLarge, 413),
        (ObjectError::Storage, 503),
    ] {
        assert_eq!(upload(Some(error)).status.as_u16(), status, "{error}");
    }
}

#[test]
fn deleting_an_article_twice_is_fine() {
    let news = Arc::new(FakeNews::default());
    let app_ = app(&news);
    let delete = |app: &Router, id: &str| {
        let path = format!("/api/v1/admin/news/{id}");
        call(app, "DELETE", &path, Some(cookie("admin")))
    };
    for id in [ARTICLE, ARTICLE, "no-id"] {
        let reply = delete(&app_, id);
        assert_eq!(
            (reply.status, parsed(&reply)),
            (StatusCode::OK, json!({ "success": true }))
        );
    }
    let id = ArticleId::parse(ARTICLE).unwrap();
    assert_eq!(*news.deleted.lock().unwrap(), [id, id]);
    let away = app(&Arc::new(FakeNews {
        away: true,
        ..FakeNews::default()
    }));
    assert_eq!(delete(&away, ARTICLE).code(), "not_ready");
}

#[test]
fn news_contracts_register_every_declared_key() {
    let inventory = built().inventory();
    for (method, path, right, request, body, response) in NEWS_ROUTES {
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
        assert_eq!(contract.response_shape_name(), Some(response));
        assert_eq!(contract.success_statuses(), &[200]);
        assert!(!contract.is_no_store());
        assert!(!contract.session_cookie_is_set());
        assert_eq!(
            contract.csrf_mode(),
            if method == "GET" {
                Csrf::NotApplicable
            } else {
                Csrf::Required
            }
        );
        let limit = match body {
            "json" => 1024 * 1024,
            "binary" => 10 * 1024 * 1024,
            _ => 0,
        };
        assert_eq!(contract.limits().max_body_bytes, limit);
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
        let list = path == "/api/v1/news";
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
            vec![("limit", ParamType::String), ("skip", ParamType::String)]
        } else {
            vec![]
        };
        assert_eq!(params, expected, "{method} {path}");
    }
}

#[test]
fn news_policy_matrix_separates_accounts_and_the_administration() {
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
                Principal::Session(Session::synthetic(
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
fn the_router_lets_only_the_named_callers_reach_the_news() {
    let router = router();
    for (method, path, _, _, _, _) in NEWS_ROUTES {
        let admin = path.starts_with("/api/v1/admin/");
        for (who, credential, reached) in [
            ("user", cookie("user"), !admin),
            ("admin", cookie("admin"), true),
            ("pending", cookie("admin-pending"), false),
            ("store", cookie("store"), false),
            ("scoped system", bearer("tok-catalog-admin"), admin),
            ("broad system", bearer("tok-admin"), false),
            ("personal", bearer("tok-catalog-personal"), !admin),
            ("device", bearer("device-catalog-admin"), !admin),
        ] {
            let status = call(&router, method, path, Some(credential)).status;
            assert_eq!(
                status != StatusCode::FORBIDDEN,
                reached,
                "{method} {path} {who}"
            );
        }
        let status = call(&router, method, path, None).status;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        if method != "GET" {
            let foreign = send(&router, method, path, &[cookie("admin")]);
            assert_eq!(foreign.code(), "csrf_rejected", "{method} {path}");
        }
    }
}

#[test]
fn settings_and_devices_require_account_credentials_with_their_right() {
    let inventory = built().inventory();
    let owner = role_rights(Role::Admin);
    for (method, path, right, store_allowed) in [
        ("GET", "/api/v1/settings", "settings:read", true),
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
        let store = Principal::Session(Session::synthetic(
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
