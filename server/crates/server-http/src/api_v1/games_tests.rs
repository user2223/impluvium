// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games over HTTP, as an administrator manages them.

use std::sync::Mutex;

use super::*;
use serde_json::{Value, json};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::games::{
    EditError, EditedGame, GameField, GamePage, GameQuery, Games, ListedGame,
};
use server_domain::ports::library::{GamePatch, GameSort, ListWindow, SortDirection};
use server_domain::ports::objects::ObjectError;
use server_domain::record_id::{GameId, LibrarySourceId, ObjectId};

const SOURCE: &str = "a0000000-0000-0000-0000-000000000001";
const GAME: &str = "b0000000-0000-0000-0000-000000000001";
const COVER: &str = "50000000-0000-0000-0000-000000000001";
const PICTURE: &str = "50000000-0000-0000-0000-000000000002";

fn parsed(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap()
}

/// Knows one game and remembers what was asked.
#[derive(Default)]
struct OneGame {
    away: bool,
    refused: Option<EditError>,
    asked: Mutex<Vec<GameQuery>>,
    edited: Mutex<Vec<(GameId, GamePatch)>>,
    upload: Option<ObjectError>,
}

fn listed() -> ListedGame {
    ListedGame {
        id: GameId::parse(GAME).unwrap(),
        name: "Half Life".into(),
        source: LibrarySourceId::parse(SOURCE).unwrap(),
        source_name: "Games".into(),
        folder: "Half_Life".into(),
        added_at: 1_767_225_600_123_456,
    }
}

fn edited() -> EditedGame {
    EditedGame {
        listed: listed(),
        short_description: "A line".into(),
        description: "# Text".into(),
        // The last moment of 1969-12-31.
        released_at: Some(-1),
        featured: true,
        cover: ObjectId::parse(COVER),
        banner: None,
        images: [PICTURE, COVER]
            .map(|id| ObjectId::parse(id).unwrap())
            .into(),
    }
}

impl Games for OneGame {
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>> {
        self.asked.lock().unwrap().push(query);
        let page = GamePage {
            games: vec![listed()],
            total: 230,
        };
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(page)
        };
        Box::pin(async move { answer })
    }

    fn game(&self, id: GameId) -> BoxFuture<'_, Result<Option<EditedGame>, StoreError>> {
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok((id.to_string() == GAME).then(edited))
        };
        Box::pin(async move { answer })
    }

    fn edit(
        &self,
        id: GameId,
        patch: GamePatch,
        _: Actor,
    ) -> BoxFuture<'_, Result<EditedGame, EditError>> {
        self.edited.lock().unwrap().push((id, patch));
        let answer = self.refused.map_or_else(|| Ok(edited()), Err);
        Box::pin(async move { answer })
    }

    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        assert_eq!(picture, b"picture");
        let answer = self
            .upload
            .map_or(Ok(ObjectId::parse(PICTURE).unwrap()), Err);
        Box::pin(async move { answer })
    }

    fn remove(&self, id: GameId, _: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(id.to_string() == GAME)
        };
        Box::pin(async move { answer })
    }
}

fn with_games(games: &Arc<OneGame>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    let registry = built_with(&Services {
        games: Arc::clone(games) as Arc<dyn Games>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

#[test]
fn games_are_listed_by_name_or_by_day_and_only_from_one_source_if_wanted() {
    let games = Arc::new(OneGame::default());
    let app = with_games(&games);
    let read = |query: &str| {
        let path = format!("/api/v1/admin/library{query}");
        call(&app, "GET", &path, Some(cookie("admin")))
    };
    assert_eq!(
        parsed(&read("")),
        json!({ "count": 230, "results": [{
            "id": GAME, "name": "Half Life", "sourceId": SOURCE, "sourceName": "Games",
            "folder": "Half_Life", "added": "2026-01-01T00:00:00.123Z"
        }] })
    );
    let all = format!("?query=half%20l&source={SOURCE}&skip=50&limit=20&sort=added&order=desc");
    assert_eq!(read(&all).status, StatusCode::OK);
    assert_eq!(read("?query=&limit=1000").status, StatusCode::OK);
    let plain = GameQuery {
        name: None,
        source: None,
        sort: GameSort::Name,
        direction: SortDirection::Ascending,
        window: ListWindow::new(0, 50),
    };
    let wanted = GameQuery {
        name: Some("half l".into()),
        source: LibrarySourceId::parse(SOURCE),
        sort: GameSort::Added,
        direction: SortDirection::Descending,
        window: ListWindow::new(50, 20),
    };
    assert_eq!(
        games.asked.lock().unwrap().split_off(0),
        [plain.clone(), wanted, plain]
    );
    for query in [
        "?source=no-id",
        "?skip=-1",
        "?limit=ten",
        "?sort=size",
        "?order=up",
    ] {
        assert_eq!(read(query).code(), "invalid_query", "{query}");
    }
    assert!(games.asked.lock().unwrap().is_empty());
    let away = with_games(&Arc::new(OneGame {
        away: true,
        ..OneGame::default()
    }));
    let reply = call(&away, "GET", "/api/v1/admin/library", Some(cookie("admin")));
    assert_eq!(reply.code(), "not_ready");
}

#[test]
fn a_game_is_removed_without_an_answer() {
    let remove = |away, id: &str| {
        let app = with_games(&Arc::new(OneGame {
            away,
            ..OneGame::default()
        }));
        let path = format!("/api/v1/admin/game/{id}/archive");
        call(&app, "POST", &path, Some(cookie("admin")))
            .status
            .as_u16()
    };
    assert_eq!(remove(false, GAME), 204);
    assert_eq!(remove(false, SOURCE), 404);
    assert_eq!(remove(false, "no-id"), 404);
    assert_eq!(remove(true, GAME), 503);
}

fn patch(app: &Router, who: (&str, String), id: &str, body: &Value) -> Reply {
    let request = Request::builder()
        .method("PATCH")
        .uri(format!("/api/v1/admin/game/{id}"))
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN)
        .header(who.0, who.1)
        .header("content-type", "application/json");
    receive(app, request.body(Body::from(body.to_string())).unwrap())
}

fn shown() -> Value {
    json!({
        "id": GAME, "name": "Half Life", "shortDescription": "A line", "description": "# Text",
        "released": "1969-12-31", "featured": true, "cover": COVER, "banner": null,
        "images": [PICTURE, COVER], "sourceId": SOURCE, "sourceName": "Games",
        "folder": "Half_Life", "added": "2026-01-01T00:00:00.123Z"
    })
}

#[test]
fn an_administrator_reads_everything_that_can_be_edited() {
    let read = |away, id: &str| {
        let app = with_games(&Arc::new(OneGame {
            away,
            ..OneGame::default()
        }));
        let path = format!("/api/v1/admin/game/{id}");
        call(&app, "GET", &path, Some(cookie("admin")))
    };
    let reply = read(false, GAME);
    assert_eq!(parsed(&reply), shown());
    assert_eq!(cache_control(&reply), Some("no-store"));
    assert_eq!(read(false, SOURCE).code(), "not_found");
    assert_eq!(read(false, "no-id").code(), "not_found");
    assert_eq!(read(true, GAME).code(), "not_ready");
}

#[test]
fn a_change_passes_on_only_what_it_names() {
    let games = Arc::new(OneGame::default());
    let app = with_games(&games);
    let nothing = GamePatch::default;
    for (body, wanted) in [
        (json!({}), nothing()),
        (
            json!({ "name": "Half-Life", "featured": false }),
            GamePatch {
                name: Some("Half-Life".into()),
                featured: Some(false),
                ..nothing()
            },
        ),
        (
            json!({ "shortDescription": "", "description": "", "released": null }),
            GamePatch {
                short_description: Some(String::new()),
                description: Some(String::new()),
                released_at: Some(None),
                ..nothing()
            },
        ),
        (
            json!({ "released": "2004-11-16" }),
            GamePatch {
                released_at: Some(Some(1_100_563_200_000_000)),
                ..nothing()
            },
        ),
        (
            json!({ "cover": COVER, "banner": null, "images": [PICTURE, COVER] }),
            GamePatch {
                cover: Some(ObjectId::parse(COVER)),
                banner: Some(None),
                carousel: Some(
                    [PICTURE, COVER]
                        .map(|id| ObjectId::parse(id).unwrap())
                        .into(),
                ),
                ..nothing()
            },
        ),
        (
            json!({ "images": [] }),
            GamePatch {
                carousel: Some(Vec::new()),
                ..nothing()
            },
        ),
    ] {
        let reply = patch(&app, cookie("admin"), GAME, &body);
        assert_eq!(parsed(&reply), shown(), "{body}");
        let id = GameId::parse(GAME).unwrap();
        assert_eq!(
            games.edited.lock().unwrap().split_off(0),
            [(id, wanted)],
            "{body}"
        );
    }
}

#[test]
fn a_change_that_is_refused_names_the_field() {
    let refused = |error, body: &Value| {
        let app = with_games(&Arc::new(OneGame {
            refused: Some(error),
            ..OneGame::default()
        }));
        patch(&app, cookie("admin"), GAME, body)
    };
    for (error, field, code) in [
        (EditError::Invalid(GameField::Name), "name", "invalid"),
        (
            EditError::Invalid(GameField::ShortDescription),
            "shortDescription",
            "invalid",
        ),
        (
            EditError::OwnPicture(GameField::Description),
            "description",
            "own_picture",
        ),
        (EditError::Invalid(GameField::Cover), "cover", "invalid"),
        (EditError::Invalid(GameField::Banner), "banner", "invalid"),
        (EditError::Invalid(GameField::Images), "images", "invalid"),
    ] {
        let reply = refused(error, &json!({}));
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            parsed(&reply)["fields"],
            json!([{ "field": field, "code": code }])
        );
    }
    assert_eq!(refused(EditError::NotFound, &json!({})).code(), "not_found");
    let away = refused(EditError::Unavailable, &json!({}));
    assert_eq!(away.code(), "not_ready");

    let games = Arc::new(OneGame::default());
    let app = with_games(&games);
    for day in ["2004-11-31", "16.11.2004", "2004-11-16T00:00:00.000Z", ""] {
        let body = json!({ "name": "Half-Life", "released": day });
        let reply = patch(&app, cookie("admin"), GAME, &body);
        assert_eq!(
            parsed(&reply)["fields"],
            json!([{ "field": "released", "code": "invalid" }]),
            "{day}"
        );
    }
    for (body, field) in [
        (json!({ "cover": "no-id" }), "cover"),
        (json!({ "banner": "" }), "banner"),
        (json!({ "images": [COVER, "no-id"] }), "images"),
    ] {
        let reply = patch(&app, cookie("admin"), GAME, &body);
        let fields = json!([{ "field": field, "code": "invalid" }]);
        assert_eq!(parsed(&reply)["fields"], fields);
    }
    for body in [json!({ "name": null }), json!({ "featured": "yes" })] {
        let reply = patch(&app, cookie("admin"), GAME, &body);
        assert_eq!(reply.code(), "invalid_json_body", "{body}");
    }
    let unknown = patch(&app, cookie("admin"), "no-id", &json!({}));
    assert_eq!(unknown.code(), "not_found");
    assert_eq!(
        patch(&app, cookie("user"), GAME, &json!({})).status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        patch(&app, bearer("tok-game-read"), GAME, &json!({})).status,
        StatusCode::FORBIDDEN
    );
    assert!(games.edited.lock().unwrap().is_empty());
}

#[test]
fn a_picture_is_uploaded_as_plain_bytes_before_a_game_names_it() {
    let upload = |refused, who: (&str, String)| {
        let app = with_games(&Arc::new(OneGame {
            upload: refused,
            ..OneGame::default()
        }));
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/admin/game/image")
            .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
            .header("origin", ORIGIN)
            .header(who.0, who.1)
            .header("content-type", "image/png");
        receive(&app, request.body(Body::from("picture")).unwrap())
    };
    let kept = upload(None, cookie("admin"));
    assert_eq!(parsed(&kept), json!({ "id": PICTURE }));
    for (error, status) in [
        (ObjectError::Empty, 400),
        (ObjectError::UnsupportedFormat, 415),
        (ObjectError::TooLarge, 413),
        (ObjectError::Storage, 503),
    ] {
        let reply = upload(Some(error), cookie("admin"));
        assert_eq!(reply.status.as_u16(), status, "{error}");
    }
    let user = upload(None, cookie("user"));
    assert_eq!(user.status, StatusCode::FORBIDDEN);
}
