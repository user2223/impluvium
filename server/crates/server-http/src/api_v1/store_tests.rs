// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games over HTTP, as people see them.

use std::sync::Mutex;

use super::*;
use serde_json::{Value, json};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{SessionKey, StoredSession};
use server_domain::ports::catalog::{
    Card, CardDetails, CardOrder, CardQuery, Cards, Catalog, Viewer,
};
use server_domain::ports::collections::{
    CollectionName, CollectionSummary, Collections, ListSummary, ListedGames, OwnList, OwnLists,
};
use server_domain::ports::library::ListWindow;
use server_domain::record_id::{CollectionId, GameId, ObjectId, UserId};

const GAME: &str = "b0000000-0000-0000-0000-000000000001";
const HIDDEN: &str = "b0000000-0000-0000-0000-000000000002";
const COVER: &str = "50000000-0000-0000-0000-000000000001";
const PICTURE: &str = "50000000-0000-0000-0000-000000000002";
const READER: &str = "10000000-0000-0000-0000-000000000001";
const KEEPER: &str = "10000000-0000-0000-0000-000000000002";

fn viewer(name: &str) -> Viewer {
    let (id, role) = match name {
        "reader" => (READER, Role::User),
        _ => (KEEPER, Role::Admin),
    };
    Viewer::new(UserId::parse(id).unwrap(), role)
}

/// Knows one game that everybody may see and remembers what was asked.
#[derive(Default)]
struct OneCard {
    away: bool,
    asked: Mutex<Vec<(Viewer, CardQuery)>>,
    opened: Mutex<Vec<(Viewer, GameId)>>,
    recommended: Mutex<Vec<Viewer>>,
}

fn card() -> Card {
    Card {
        id: GameId::parse(GAME).unwrap(),
        name: "Half Life".into(),
        added_at: 1_767_225_600_123_456,
        cover: ObjectId::parse(COVER),
    }
}

fn shown() -> Value {
    json!({ "id": GAME, "name": "Half Life", "added": "2026-01-01T00:00:00.123Z", "cover": COVER })
}

impl OneCard {
    fn answer<T>(&self, value: T) -> Result<T, StoreError> {
        if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(value)
        }
    }
}

impl Catalog for OneCard {
    fn cards(&self, viewer: Viewer, query: CardQuery) -> BoxFuture<'_, Result<Cards, StoreError>> {
        self.asked.lock().unwrap().push((viewer, query));
        let cards = Cards {
            games: vec![card()],
            total: 230,
        };
        Box::pin(async { self.answer(cards) })
    }

    fn featured(&self, viewer: Viewer) -> BoxFuture<'_, Result<Vec<Card>, StoreError>> {
        self.recommended.lock().unwrap().push(viewer);
        Box::pin(async { self.answer(vec![card()]) })
    }

    fn details(
        &self,
        viewer: Viewer,
        id: GameId,
    ) -> BoxFuture<'_, Result<Option<CardDetails>, StoreError>> {
        self.opened.lock().unwrap().push((viewer, id));
        let game = (id.to_string() == GAME).then(|| CardDetails {
            card: card(),
            short_description: "A line".into(),
            description: "# Text".into(),
            // The last moment of 2004-11-16.
            released_at: Some(1_100_649_599_999_999),
            banner: None,
            images: [PICTURE, COVER]
                .map(|id| ObjectId::parse(id).unwrap())
                .into(),
        });
        Box::pin(async { self.answer(game) })
    }
}

/// The accounts `reader` and `keeper`, an administrator, besides the access without an account.
fn accounts() -> Table {
    let Table(mut entries) = table();
    for (name, id, role) in [
        ("reader", READER, Role::User),
        ("keeper", KEEPER, Role::Admin),
    ] {
        let session = StoredSession {
            key: SessionKey::new([7; 32]),
            user: UserId::parse(id).unwrap(),
            role,
            login_age_secs: 601,
        };
        entries.insert(name, Principal::Session(Session::browser(session)));
    }
    Table(entries)
}

fn app(services: &Services) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(accounts()),
    );
    build_with(built_with(services), context, &AppOptions::default()).into_router()
}

fn with_catalog(catalog: &Arc<OneCard>) -> Router {
    app(&Services {
        catalog: Arc::clone(catalog) as Arc<dyn Catalog>,
        ..Services::default()
    })
}

fn parsed(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap()
}

#[test]
fn the_store_asks_for_the_account_that_looks() {
    let catalog = Arc::new(OneCard::default());
    let app = with_catalog(&catalog);
    let read = |who: &str, query: &str| {
        let path = format!("/api/v1/store{query}");
        call(&app, "GET", &path, Some(cookie(who)))
    };
    let reply = read("reader", "");
    assert_eq!(
        parsed(&reply),
        json!({ "results": [shown()], "count": 230 })
    );
    assert_eq!(cache_control(&reply), Some("no-store"));
    let all = "?query=half%20l%25&sort=newest&skip=50&limit=20";
    assert_eq!(read("keeper", all).status, StatusCode::OK);
    assert_eq!(
        read("reader", "?query=&sort=name&limit=1000").status,
        StatusCode::OK
    );
    let plain = CardQuery {
        name: None,
        order: CardOrder::Name,
        window: ListWindow::new(0, 50),
    };
    let wanted = CardQuery {
        name: Some("half l%".into()),
        order: CardOrder::Newest,
        window: ListWindow::new(50, 20),
    };
    assert_eq!(
        catalog.asked.lock().unwrap().split_off(0),
        [
            (viewer("reader"), plain.clone()),
            (viewer("keeper"), wanted),
            (viewer("reader"), plain)
        ]
    );
    for query in ["?skip=-1", "?limit=ten", "?sort=size"] {
        assert_eq!(read("reader", query).code(), "invalid_query", "{query}");
    }
    assert!(catalog.asked.lock().unwrap().is_empty());
    assert_eq!(read("reader", "?sort=released").status, StatusCode::OK);
    let (_, query) = catalog.asked.lock().unwrap().remove(0);
    assert_eq!(query.order, CardOrder::Released);
}

#[test]
fn recommended_games_look_like_those_of_the_list() {
    let catalog = Arc::new(OneCard::default());
    let app = with_catalog(&catalog);
    let path = "/api/v1/store/featured";
    let reply = call(&app, "GET", path, Some(cookie("reader")));
    assert_eq!(parsed(&reply), json!([shown()]));
    assert_eq!(cache_control(&reply), Some("no-store"));
    assert_eq!(*catalog.recommended.lock().unwrap(), [viewer("reader")]);
}

#[test]
fn a_hidden_game_answers_like_one_that_does_not_exist() {
    let catalog = Arc::new(OneCard::default());
    let app = with_catalog(&catalog);
    let open = |id: &str| {
        let path = format!("/api/v1/games/{id}");
        call(&app, "GET", &path, Some(cookie("reader")))
    };
    let reply = open(GAME);
    let mut page = shown();
    page["shortDescription"] = json!("A line");
    page["description"] = json!("# Text");
    page["released"] = json!("2004-11-16");
    page["banner"] = Value::Null;
    page["images"] = json!([PICTURE, COVER]);
    assert_eq!(parsed(&reply), page);
    assert_eq!(cache_control(&reply), Some("no-store"));
    let answer = |id| {
        let reply = open(id);
        let mut body = parsed(&reply);
        body.as_object_mut().unwrap().remove("request_id");
        (reply.status, body)
    };
    assert_eq!(answer(HIDDEN).0, StatusCode::NOT_FOUND);
    assert_eq!(answer(HIDDEN), answer("no-id"));
    let id = |id| GameId::parse(id).unwrap();
    assert_eq!(
        catalog.opened.lock().unwrap().split_off(0),
        [GAME, HIDDEN, HIDDEN].map(|game| (viewer("reader"), id(game)))
    );
}

#[test]
fn access_without_an_account_and_a_missing_database_show_no_games() {
    for path in [
        "/api/v1/store",
        "/api/v1/store/featured",
        "/api/v1/games/{id}",
    ] {
        let catalog = Arc::new(OneCard::default());
        let app = with_catalog(&catalog);
        for (who, status) in [
            (Some(cookie("admin")), 401),
            (Some(bearer("tok-catalog-personal")), 401),
            (Some(bearer("device-catalog-admin")), 401),
            (Some(bearer("tok-catalog-admin")), 403),
            (Some(cookie("pending")), 403),
            (None, 401),
        ] {
            let reply = call(&app, "GET", path, who.clone());
            assert_eq!(reply.status.as_u16(), status, "{path} {who:?}");
        }
        assert!(catalog.asked.lock().unwrap().is_empty());
        assert!(catalog.opened.lock().unwrap().is_empty());
        assert!(catalog.recommended.lock().unwrap().is_empty());

        let away = with_catalog(&Arc::new(OneCard {
            away: true,
            ..OneCard::default()
        }));
        let reply = call(&away, "GET", path, Some(cookie("reader")));
        assert_eq!(reply.code(), "not_ready", "{path}");
    }
}

const COLLECTION: &str = "c0000000-0000-0000-0000-000000000001";
const OTHER: &str = "c0000000-0000-0000-0000-000000000002";

#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Lists(Option<GameId>),
    Games(OwnList, CardQuery),
    Create(String),
    Delete(CollectionId),
    Add(OwnList, GameId),
    Remove(OwnList, GameId),
}

/// Knows a library and one collection and remembers what was asked.
#[derive(Default)]
struct OneCollection {
    away: bool,
    asked: Mutex<Vec<(Viewer, Asked)>>,
}

fn own(id: &str) -> OwnList {
    OwnList::Collection(CollectionId::parse(id).unwrap())
}

impl OneCollection {
    fn see<T>(&self, viewer: Viewer, asked: Asked, answer: T) -> Result<T, StoreError> {
        self.asked.lock().unwrap().push((viewer, asked));
        if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(answer)
        }
    }

    fn knows(list: OwnList) -> bool {
        list == OwnList::Library || list == own(COLLECTION)
    }
}

impl Collections for OneCollection {
    fn lists(
        &self,
        viewer: Viewer,
        game: Option<GameId>,
    ) -> BoxFuture<'_, Result<OwnLists, StoreError>> {
        let lists = OwnLists {
            library: ListSummary {
                games: 3,
                holds_game: true,
            },
            collections: vec![CollectionSummary {
                id: CollectionId::parse(COLLECTION).unwrap(),
                name: "To play".into(),
                summary: ListSummary::default(),
            }],
        };
        let answer = self.see(viewer, Asked::Lists(game), lists);
        Box::pin(async move { answer })
    }

    fn games(
        &self,
        viewer: Viewer,
        list: OwnList,
        query: CardQuery,
    ) -> BoxFuture<'_, Result<Option<ListedGames>, StoreError>> {
        let games = Self::knows(list).then(|| ListedGames {
            name: (list != OwnList::Library).then(|| "To play".into()),
            cards: Cards {
                games: vec![card()],
                total: 1,
            },
        });
        let answer = self.see(viewer, Asked::Games(list, query), games);
        Box::pin(async move { answer })
    }

    fn create(
        &self,
        viewer: Viewer,
        name: CollectionName,
    ) -> BoxFuture<'_, Result<CollectionId, StoreError>> {
        let id = CollectionId::parse(COLLECTION).unwrap();
        let answer = self.see(viewer, Asked::Create(name.as_str().into()), id);
        Box::pin(async move { answer })
    }

    fn delete(&self, viewer: Viewer, id: CollectionId) -> BoxFuture<'_, Result<bool, StoreError>> {
        let known = Self::knows(OwnList::Collection(id));
        let answer = self.see(viewer, Asked::Delete(id), known);
        Box::pin(async move { answer })
    }

    fn add(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        let known = Self::knows(list) && game.to_string() == GAME;
        let answer = self.see(viewer, Asked::Add(list, game), known);
        Box::pin(async move { answer })
    }

    fn remove(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>> {
        let answer = self.see(viewer, Asked::Remove(list, game), Self::knows(list));
        Box::pin(async move { answer })
    }
}

fn with_collections(collections: &Arc<OneCollection>) -> Router {
    app(&Services {
        collections: Arc::clone(collections) as Arc<dyn Collections>,
        ..Services::default()
    })
}

fn submit(app: &Router, method: &str, path: &str, who: &str, body: &Value) -> Reply {
    let (name, value) = cookie(who);
    let request = Request::builder()
        .method(method)
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header(name, value)
        .header("origin", ORIGIN)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    receive(app, request)
}

#[test]
fn an_account_reads_its_library_and_its_collections() {
    let collections = Arc::new(OneCollection::default());
    let app = with_collections(&collections);
    let read = |path: &str| {
        let path = format!("/api/v1/collection{path}");
        call(&app, "GET", &path, Some(cookie("reader")))
    };
    let reply = read(&format!("?game={GAME}"));
    assert_eq!(cache_control(&reply), Some("no-store"));
    assert_eq!(
        parsed(&reply),
        json!({
            "library": { "games": 3, "hasGame": true },
            "collections": [
                { "id": COLLECTION, "name": "To play", "games": 0, "hasGame": false }
            ],
        })
    );
    assert_eq!(read("").status, StatusCode::OK);
    let games = |name| json!({ "name": name, "results": [shown()], "count": 1 });
    assert_eq!(parsed(&read("/default?query=half")), games(Value::Null));
    let one = read(&format!("/{COLLECTION}?sort=newest&skip=50"));
    assert_eq!(parsed(&one), games(json!("To play")));
    assert_eq!(read(&format!("/{OTHER}")).code(), "not_found");

    let game = GameId::parse(GAME);
    let query = |name: Option<&str>, order, skip| CardQuery {
        name: name.map(Into::into),
        order,
        window: ListWindow::new(skip, 50),
    };
    let asked = [
        Asked::Lists(game),
        Asked::Lists(None),
        Asked::Games(OwnList::Library, query(Some("half"), CardOrder::Name, 0)),
        Asked::Games(own(COLLECTION), query(None, CardOrder::Newest, 50)),
        Asked::Games(own(OTHER), query(None, CardOrder::Name, 0)),
    ];
    assert_eq!(
        collections.asked.lock().unwrap().split_off(0),
        asked.map(|asked| (viewer("reader"), asked))
    );
    for (path, code) in [
        ("?game=no-id", "invalid_query"),
        ("/default?skip=-1", "invalid_query"),
        ("/no-id", "not_found"),
    ] {
        assert_eq!(read(path).code(), code, "{path}");
    }
    assert!(collections.asked.lock().unwrap().is_empty());
}

#[test]
fn an_account_changes_its_library_and_its_collections() {
    let collections = Arc::new(OneCollection::default());
    let app = with_collections(&collections);
    let send = |method: &str, path: &str, body: &Value| {
        let path = format!("/api/v1/collection{path}");
        submit(&app, method, &path, "keeper", body)
    };
    let created = send("POST", "", &json!({ "name": " To play " }));
    assert_eq!(parsed(&created), json!({ "id": COLLECTION }));
    for name in ["", "  ", "a\nb"] {
        let refused = send("POST", "", &json!({ "name": name }));
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            parsed(&refused)["fields"],
            json!([{ "field": "name", "code": "invalid" }])
        );
    }

    let (game, hidden) = (json!({ "id": GAME }), json!({ "id": HIDDEN }));
    let entry = |id: &str| format!("/{id}/entry");
    for (method, path, body, status) in [
        ("POST", "/default/entry".to_owned(), &game, 204),
        ("POST", entry(COLLECTION), &game, 204),
        ("POST", entry(COLLECTION), &hidden, 404),
        ("POST", entry(OTHER), &game, 404),
        ("DELETE", "/default/entry".to_owned(), &game, 204),
        ("DELETE", entry(COLLECTION), &hidden, 204),
        ("DELETE", entry(OTHER), &game, 404),
        ("DELETE", format!("/{COLLECTION}"), &game, 204),
        ("DELETE", format!("/{OTHER}"), &game, 404),
    ] {
        let reply = send(method, &path, body);
        assert_eq!(reply.status.as_u16(), status, "{method} {path} {body}");
        assert_eq!(reply.body.is_empty(), status == 204);
    }
    let id = |id| GameId::parse(id).unwrap();
    let asked = [
        Asked::Create("To play".into()),
        Asked::Add(OwnList::Library, id(GAME)),
        Asked::Add(own(COLLECTION), id(GAME)),
        Asked::Add(own(COLLECTION), id(HIDDEN)),
        Asked::Add(own(OTHER), id(GAME)),
        Asked::Remove(OwnList::Library, id(GAME)),
        Asked::Remove(own(COLLECTION), id(HIDDEN)),
        Asked::Remove(own(OTHER), id(GAME)),
        Asked::Delete(CollectionId::parse(COLLECTION).unwrap()),
        Asked::Delete(CollectionId::parse(OTHER).unwrap()),
    ];
    assert_eq!(
        collections.asked.lock().unwrap().split_off(0),
        asked.map(|asked| (viewer("keeper"), asked))
    );
    let nobody = submit(
        &app,
        "POST",
        "/api/v1/collection/default/entry",
        "admin",
        &game,
    );
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    assert!(collections.asked.lock().unwrap().is_empty());
    let away = with_collections(&Arc::new(OneCollection {
        away: true,
        ..OneCollection::default()
    }));
    let reply = submit(
        &away,
        "POST",
        "/api/v1/collection/default/entry",
        "reader",
        &game,
    );
    assert_eq!(reply.code(), "not_ready");
}
