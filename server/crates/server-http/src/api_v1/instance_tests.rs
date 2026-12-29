// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The name, the logo and the pictures of the server over HTTP.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{Actor, SessionKey, StoredSession};
use server_domain::ports::catalog::Viewer;
use server_domain::ports::instance::{Appearance, AppearanceError, Instance, InstanceSettings};
use server_domain::ports::library::ObjectMetadata;
use server_domain::ports::objects::{
    FoundObject, NewObject, ObjectContent, ObjectError, ObjectStore, ObjectUpload,
};
use server_domain::record_id::{ObjectId, UserId};

use super::*;

const LOGO: &str = "80000000-0000-0000-0000-000000000001";
const ARTICLE: &str = "80000000-0000-0000-0000-000000000002";
/// A logo that the server does not show.
const SPARE: &str = "80000000-0000-0000-0000-000000000005";
const LOST: &str = "80000000-0000-0000-0000-000000000003";
const AWAY: &str = "80000000-0000-0000-0000-000000000004";
const BYTES: &[u8] = b"the bytes of a picture";
const ETAG: &str = "\"0707070707070707070707070707070707070707070707070707070707070707\"";
const SETTINGS: &str = "/api/v1/admin/settings";
const UPLOAD: &str = "/api/v1/admin/settings/logo";

fn id(text: &str) -> ObjectId {
    ObjectId::parse(text).unwrap()
}

/// Answers changes with what a test puts there and remembers what arrived.
struct FakeInstance {
    change: Result<(), AppearanceError>,
    upload: Result<ObjectId, ObjectError>,
    seen: Mutex<Vec<Appearance>>,
}

impl Default for FakeInstance {
    fn default() -> Self {
        Self {
            change: Ok(()),
            upload: Ok(id(LOGO)),
            seen: Mutex::default(),
        }
    }
}

impl FakeInstance {
    fn with_logo() -> Self {
        let shown = Appearance {
            name: "Example".into(),
            logo: Some(id(LOGO)),
        };
        Self {
            seen: Mutex::new(vec![shown]),
            ..Self::default()
        }
    }
}

impl Instance for FakeInstance {
    fn external_address(&self) -> &str {
        ORIGIN
    }

    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        let set = self.seen.lock().unwrap().last().cloned();
        let shown = set.unwrap_or(Appearance {
            name: "Example".into(),
            logo: None,
        });
        Box::pin(async move {
            Ok(InstanceSettings {
                name: shown.name,
                logo: shown.logo,
                show_game_panel_text_decoration: true,
            })
        })
    }

    fn set_appearance(
        &self,
        appearance: Appearance,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), AppearanceError>> {
        assert_eq!(by.address, std::net::IpAddr::from([192, 0, 2, 1]));
        if self.change.is_ok() {
            self.seen.lock().unwrap().push(appearance);
        }
        Box::pin(async { self.change })
    }

    fn upload_logo(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        assert_eq!(picture, BYTES);
        Box::pin(async { self.upload })
    }
}

struct Content {
    metadata: ObjectMetadata,
    bytes: Option<Vec<u8>>,
    reads: Arc<AtomicU32>,
}

impl ObjectContent for Content {
    fn metadata(&self) -> &ObjectMetadata {
        &self.metadata
    }

    fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, ObjectError>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let part = self.bytes.take();
        Box::pin(async { Ok(part) })
    }
}

/// One object of each kind, a lost one and one whose record cannot be read.
/// Counts how often somebody asked for bytes.
#[derive(Default)]
struct FakeObjects {
    reads: Arc<AtomicU32>,
    opens: Arc<AtomicU32>,
}

/// The picture of a game that only the account `reader` may see.
const COVER: &str = "82000000-0000-0000-0000-000000000001";
const READER: &str = "10000000-0000-0000-0000-000000000001";
const STRANGER: &str = "10000000-0000-0000-0000-000000000002";

const HIDDEN: [(&str, ObjectPurpose, ObjectVisibility); 8] = {
    use ObjectPurpose::{
        ArticleImage, Avatar, CompanyImage, GameImage, Manifest, SaveRevision, Screenshot,
        ServerLogo,
    };
    use ObjectVisibility::{Owner, Users};
    [
        ("81000000-0000-0000-0000-000000000001", GameImage, Owner),
        ("81000000-0000-0000-0000-000000000002", CompanyImage, Users),
        ("81000000-0000-0000-0000-000000000003", Avatar, Users),
        ("81000000-0000-0000-0000-000000000004", Manifest, Users),
        ("81000000-0000-0000-0000-000000000005", SaveRevision, Owner),
        ("81000000-0000-0000-0000-000000000006", Screenshot, Users),
        // Owned by an account that is gone.
        ("81000000-0000-0000-0000-000000000007", ArticleImage, Owner),
        ("81000000-0000-0000-0000-000000000008", ServerLogo, Owner),
    ]
};

impl ObjectStore for FakeObjects {
    fn upload(&self, _: NewObject) -> BoxFuture<'_, Result<Box<dyn ObjectUpload>, ObjectError>> {
        unreachable!("the route of a picture knows its purpose")
    }

    fn find(
        &self,
        id: ObjectId,
        viewer: Option<Viewer>,
    ) -> BoxFuture<'_, Result<Option<FoundObject>, StoreError>> {
        let text = id.to_string();
        let kind = match text.as_str() {
            LOGO | SPARE => Ok(Some((ObjectPurpose::ServerLogo, ObjectVisibility::Public))),
            ARTICLE | LOST => Ok(Some((ObjectPurpose::ArticleImage, ObjectVisibility::Users))),
            COVER => Ok(Some((ObjectPurpose::GameImage, ObjectVisibility::Users))),
            AWAY => Err(StoreError::Unavailable),
            text => Ok(HIDDEN
                .iter()
                .find(|(hidden, _, _)| *hidden == text)
                .map(|(_, purpose, visibility)| (*purpose, *visibility))),
        };
        let reader = UserId::parse(READER).unwrap();
        let sees = viewer.is_some_and(|viewer| viewer.account() == reader);
        Box::pin(async move {
            Ok(kind?.map(|(purpose, visibility)| FoundObject {
                metadata: ObjectMetadata {
                    id,
                    sha256: [7; 32],
                    size: BYTES.len() as u64,
                    media_type: "image/webp".into(),
                    purpose,
                    visibility,
                    owner: None,
                    created_at: 0,
                },
                in_visible_game: sees && id.to_string() == COVER,
            }))
        })
    }

    fn open(
        &self,
        id: ObjectId,
    ) -> BoxFuture<'_, Result<Option<Box<dyn ObjectContent>>, ObjectError>> {
        self.opens.fetch_add(1, Ordering::Relaxed);
        let reads = Arc::clone(&self.reads);
        Box::pin(async move {
            if id.to_string() == LOST {
                return Err(ObjectError::Storage);
            }
            let found = self.find(id, None).await?;
            Ok(found.map(|found| {
                Box::new(Content {
                    metadata: found.metadata,
                    bytes: Some(BYTES.to_vec()),
                    reads,
                }) as Box<dyn ObjectContent>
            }))
        })
    }
}

fn app(instance: FakeInstance) -> Router {
    app_with(instance, FakeObjects::default())
}

fn app_with(instance: FakeInstance, objects: FakeObjects) -> Router {
    let mut table = table();
    let user = role_rights(Role::User);
    table.0.insert("tok-object", token(&["object:read"], user));
    let admin = role_rights(Role::Admin);
    table.0.insert("tok-games", token(&["game:update"], admin));
    for (name, id) in [("reader", READER), ("stranger", STRANGER)] {
        let session = StoredSession {
            key: SessionKey::new([7; 32]),
            user: UserId::parse(id).unwrap(),
            role: Role::User,
            login_age_secs: 601,
        };
        let session = Principal::Session(Session::browser(session));
        table.0.insert(name, session);
    }
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table),
    );
    let registry = built_with(&Services {
        instance: Arc::new(instance),
        objects: Arc::new(objects),
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn object(app: &Router, method: &str, id: &str, headers: &[(&str, String)]) -> Reply {
    send(app, method, &format!("/api/v1/object/{id}"), headers)
}

fn header<'a>(reply: &'a Reply, name: &str) -> Option<&'a str> {
    let value = reply.headers.get(name)?;
    Some(value.to_str().unwrap())
}

fn submit(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Reply {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))));
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    receive(app, builder.body(Body::from(body.to_vec())).unwrap())
}

fn patch(app: &Router, credential: &str, body: &Value) -> Reply {
    let headers = [
        cookie(credential),
        origin(),
        ("content-type", "application/json".into()),
    ];
    submit(
        app,
        "PATCH",
        SETTINGS,
        &headers,
        body.to_string().as_bytes(),
    )
}

fn parsed(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap()
}

#[test]
fn everybody_learns_the_name_the_logo_and_the_address() {
    let app = app(FakeInstance::default());
    let server = parsed(&call(&app, "GET", "/api/v1", None));
    assert_eq!(server["external"], ORIGIN);
    assert_eq!(server["serverName"], "Example");
    assert_eq!(server["mLogoObjectId"], Value::Null);
}

#[test]
fn settings_show_what_every_account_may_know() {
    let app = app(FakeInstance::default());
    let reply = call(&app, "GET", "/api/v1/settings", Some(cookie("user")));
    assert_eq!(
        parsed(&reply),
        json!({
            "generalSettings": { "serverName": "Example", "mLogoObjectId": null },
            "store": { "showGamePanelTextDecoration": true },
        })
    );
}

#[test]
fn a_picture_comes_with_its_type_and_must_be_checked_again() {
    let objects = FakeObjects::default();
    let opens = Arc::clone(&objects.opens);
    let reads = Arc::clone(&objects.reads);
    let reads = || reads.swap(0, Ordering::Relaxed);
    let app = app_with(FakeInstance::with_logo(), objects);
    let admin = cookie("admin");
    // One part and the end. All who load the logo share what was read once.
    for (method, id, asked) in [
        ("HEAD", LOGO, 0),
        ("GET", LOGO, 2),
        ("GET", LOGO, 0),
        ("GET", ARTICLE, 2),
        ("GET", ARTICLE, 2),
        ("GET", SPARE, 2),
        ("GET", LOGO, 0),
    ] {
        let reply = object(&app, method, id, std::slice::from_ref(&admin));
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(header(&reply, "content-type"), Some("image/webp"));
        assert_eq!(header(&reply, "x-content-type-options"), Some("nosniff"));
        assert_eq!(header(&reply, "etag"), Some(ETAG));
        assert_eq!(cache_control(&reply), Some("private, no-cache"));
        assert_eq!(header(&reply, "content-length"), Some("22"));
        let body: &[u8] = if method == "GET" { BYTES } else { b"" };
        assert_eq!(reply.body, body);
        assert_eq!(reads(), asked, "{method} {id}");
    }
    opens.store(0, Ordering::Relaxed);
    for (known, status) in [
        (ETAG.to_owned(), 304),
        (format!("\"other\", W/{ETAG}"), 304),
        ("*".into(), 304),
        ("\"other\"".into(), 200),
        (String::new(), 200),
    ] {
        for method in ["GET", "HEAD"] {
            let headers = [admin.clone(), ("if-none-match", known.clone())];
            let reply = object(&app, method, ARTICLE, &headers);
            assert_eq!(reply.status.as_u16(), status, "{method} {known}");
            assert_eq!(header(&reply, "etag"), Some(ETAG));
            assert_eq!(cache_control(&reply), Some("private, no-cache"));
            let sent = method == "GET" && status == 200;
            assert_eq!(reads() > 0, sent);
            assert_eq!(opens.swap(0, Ordering::Relaxed) > 0, sent);
        }
    }
}

#[test]
fn whoever_may_not_see_a_picture_learns_nothing_about_it() {
    let objects = FakeObjects::default();
    let reads = Arc::clone(&objects.reads);
    let app = app_with(FakeInstance::with_logo(), objects);
    let callers = [
        ("nobody", None, false),
        ("an ended session", Some(cookie("ended")), false),
        ("an open second factor", Some(cookie("pending")), false),
        (
            "a token without the right",
            Some(bearer("tok-settings")),
            false,
        ),
        ("a token with the right", Some(bearer("tok-object")), true),
        ("a user", Some(cookie("user")), true),
        ("an administrator", Some(cookie("admin")), true),
    ];
    for (who, credential, reads_articles) in callers {
        for method in ["GET", "HEAD"] {
            // The answer without and with the validator of the picture.
            let answers = |id: &str| {
                [false, true].map(|known| {
                    let mut headers: Vec<_> = credential.clone().into_iter().collect();
                    if known {
                        headers.push(("if-none-match", ETAG.to_owned()));
                    }
                    object(&app, method, id, &headers).status.as_u16()
                })
            };
            assert_eq!(answers(LOGO), [200, 304], "{method} {who}");
            let article = if reads_articles {
                [200, 304]
            } else {
                [404, 404]
            };
            assert_eq!(answers(ARTICLE), article, "{method} {who}");
            let sets_the_logo = who == "an administrator";
            let spare = if sets_the_logo {
                [200, 304]
            } else {
                [404, 404]
            };
            assert_eq!(answers(SPARE), spare, "{method} {who}");
            reads.store(0, Ordering::Relaxed);
            for (hidden, purpose, _) in HIDDEN {
                assert_eq!(answers(hidden), [404, 404], "{method} {who} {purpose:?}");
            }
            // Nobody looks for the file before it is needed.
            let lost = match (reads_articles, method) {
                (true, "GET") => [404, 304],
                (true, _) => [200, 304],
                (false, _) => [404, 404],
            };
            assert_eq!(answers(LOST), lost, "{method} {who}");
            for id in [ID, "..%2Fkeys", "%3Cid%3E", "LOGO"] {
                assert_eq!(answers(id), [404, 404], "{method} {who} {id}");
            }
            assert_eq!(answers(AWAY), [503, 503], "{method} {who}");
            if !reads_articles {
                assert_eq!(answers(ARTICLE), [404, 404]);
            }
            if !sets_the_logo {
                assert_eq!(answers(SPARE), [404, 404]);
            }
            assert_eq!(reads.load(Ordering::Relaxed), 0, "{method} {who}");
        }
    }
    let hidden = object(&app, "GET", ARTICLE, &[]);
    assert_eq!(hidden.code(), "not_found");
    assert_eq!(cache_control(&hidden), Some("no-store"));
}

#[test]
fn a_picture_of_a_game_is_for_those_who_see_the_game_or_edit_games() {
    let app = app_with(FakeInstance::default(), FakeObjects::default());
    for (who, credential, sees) in [
        ("nobody", None, false),
        ("an open second factor", Some(cookie("pending")), false),
        ("somebody who sees the game", Some(cookie("reader")), true),
        ("somebody who does not", Some(cookie("stranger")), false),
        ("a token that reads", Some(bearer("tok-object")), false),
        ("a token that edits", Some(bearer("tok-games")), true),
        ("an administrator", Some(cookie("admin")), true),
    ] {
        for method in ["GET", "HEAD"] {
            for (known, seen) in [("\"other\"", 200), (ETAG, 304)] {
                let mut headers: Vec<_> = credential.clone().into_iter().collect();
                headers.push(("if-none-match", known.to_owned()));
                let status = object(&app, method, COVER, &headers).status.as_u16();
                assert_eq!(status, if sees { seen } else { 404 }, "{method} {who}");
            }
        }
    }
}

#[test]
fn administrators_set_the_name_and_the_logo() {
    let app = app(FakeInstance::default());
    let section = |name: &str, logo: Value| json!({ "generalSettings": { "serverName": name, "mLogoObjectId": logo } });
    let shown = |reply: &Reply| parsed(reply)["generalSettings"].clone();
    for (name, logo) in [("Cellar", json!(LOGO)), ("Attic", Value::Null)] {
        let body = section(name, logo);
        let reply = patch(&app, "admin", &body);
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(shown(&reply), body["generalSettings"]);
        // Without a section nothing changes.
        let reply = patch(&app, "admin", &json!({}));
        assert_eq!(shown(&reply), body["generalSettings"]);
    }
    for (body, code) in [
        (section("Other", json!("no id")), "invalid_request_body"),
        (section("Other", json!("")), "invalid_request_body"),
        (
            json!({ "generalSettings": { "serverName": "Other" } }),
            "invalid_json_body",
        ),
        (json!({ "generalSettings": null }), "invalid_json_body"),
    ] {
        let reply = patch(&app, "admin", &body);
        assert_eq!(
            (reply.status.as_u16(), reply.code()),
            (400, code.into()),
            "{body}"
        );
    }
    let refused = patch(&app, "user", &section("Other", Value::Null));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let reply = patch(&app, "admin", &json!({}));
    assert_eq!(shown(&reply)["serverName"], "Attic");
}

#[test]
fn a_refused_name_or_logo_is_named() {
    let body = json!({ "generalSettings": { "serverName": "Name", "mLogoObjectId": LOGO } });
    for (error, status, field) in [
        (AppearanceError::InvalidName, 400, json!("serverName")),
        (AppearanceError::UnknownLogo, 400, json!("mLogoObjectId")),
        (AppearanceError::Unavailable, 503, Value::Null),
    ] {
        let app = app(FakeInstance {
            change: Err(error),
            ..FakeInstance::default()
        });
        let reply = patch(&app, "admin", &body);
        assert_eq!(reply.status.as_u16(), status);
        assert_eq!(parsed(&reply)["fields"][0]["field"], field);
    }
}

#[test]
fn a_logo_is_uploaded_as_plain_bytes() {
    let upload = |instance: FakeInstance, headers: &[(&str, String)]| {
        submit(&app(instance), "POST", UPLOAD, headers, BYTES)
    };
    let admin = [cookie("admin"), origin()];
    let reply = upload(FakeInstance::default(), &admin);
    assert_eq!(
        (reply.status, parsed(&reply)),
        (StatusCode::OK, json!({ "id": LOGO }))
    );
    for (error, status) in [
        (ObjectError::Empty, 400),
        (ObjectError::UnsupportedFormat, 415),
        (ObjectError::TooLarge, 413),
        (ObjectError::Storage, 503),
        (ObjectError::Store(StoreError::Unavailable), 503),
    ] {
        let instance = FakeInstance {
            upload: Err(error),
            ..FakeInstance::default()
        };
        assert_eq!(upload(instance, &admin).status.as_u16(), status, "{error}");
    }
    let foreign = ("origin", "https://other.example.test".to_owned());
    let long = ("content-length", (10 * 1024 * 1024 + 1).to_string());
    for (headers, status) in [
        (vec![origin()], 401),
        (vec![cookie("user"), origin()], 403),
        (vec![cookie("admin"), foreign], 403),
        (vec![cookie("admin")], 403),
        (vec![cookie("admin"), origin(), long], 413),
    ] {
        let reply = send(&app(FakeInstance::default()), "POST", UPLOAD, &headers);
        assert_eq!(reply.status.as_u16(), status, "{headers:?}");
    }
}
