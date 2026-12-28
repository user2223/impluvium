// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games over HTTP, as people see them.

use std::sync::Mutex;

use super::*;
use serde_json::{Value, json};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{SessionKey, StoredSession};
use server_domain::ports::catalog::{Card, CardOrder, CardQuery, Cards, Catalog, Viewer};
use server_domain::ports::library::ListWindow;
use server_domain::record_id::{GameId, UserId};

const GAME: &str = "b0000000-0000-0000-0000-000000000001";
const HIDDEN: &str = "b0000000-0000-0000-0000-000000000002";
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
}

fn card() -> Card {
    Card {
        id: GameId::parse(GAME).unwrap(),
        name: "Half Life".into(),
        added_at: 1_767_225_600_123_456,
    }
}

fn shown() -> Value {
    json!({ "id": GAME, "name": "Half Life", "added": "2026-01-01T00:00:00.123Z" })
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

    fn card(&self, viewer: Viewer, id: GameId) -> BoxFuture<'_, Result<Option<Card>, StoreError>> {
        self.opened.lock().unwrap().push((viewer, id));
        let card = (id.to_string() == GAME).then(card);
        Box::pin(async { self.answer(card) })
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
    assert_eq!(parsed(&reply), shown());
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
    for path in ["/api/v1/store", "/api/v1/games/{id}"] {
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

        let away = with_catalog(&Arc::new(OneCard {
            away: true,
            ..OneCard::default()
        }));
        let reply = call(&away, "GET", path, Some(cookie("reader")));
        assert_eq!(reply.code(), "not_ready", "{path}");
    }
}
