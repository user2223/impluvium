// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The sources of the library over HTTP.

use std::sync::Mutex;

use super::*;
use serde_json::{Value, json};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::games::{GamePage, GameQuery, Games, ListedGame};
use server_domain::ports::library::{GameSort, LibrarySourceFields, ListWindow, SortDirection};
use server_domain::ports::sources::{
    AddedGames, FolderOutcome, FolderProblem, FreeFolder, KnownFolder, LibraryPlace, ListedSource,
    Obstacle, SourceContents, SourceError, SourceState, Sources, WantedGame,
};
use server_domain::record_id::{GameId, LibrarySourceId};

const SOURCE: &str = "a0000000-0000-0000-0000-000000000001";
const GAME: &str = "b0000000-0000-0000-0000-000000000001";
const PATH: &str = "/api/v1/admin/library/sources";

/// Answers with what a test puts there and remembers what arrived.
#[derive(Default)]
struct FakeSources {
    away: bool,
    refused: Option<SourceError>,
    contents: Option<SourceContents>,
    added: Option<AddedGames>,
    wanted: Mutex<Vec<(String, WantedGame)>>,
    saved: Mutex<Vec<(Option<LibrarySourceId>, LibrarySourceFields)>>,
    removed: Mutex<Vec<LibrarySourceId>>,
}

fn source() -> ListedSource {
    ListedSource {
        id: LibrarySourceId::parse(SOURCE).unwrap(),
        name: "Games".into(),
        root: "/library/nas".into(),
        games: 3,
    }
}

fn shown() -> Value {
    json!({ "id": SOURCE, "name": "Games", "folder": "/library/nas", "games": 3 })
}

impl FakeSources {
    fn answer(&self) -> Result<ListedSource, SourceError> {
        self.refused.clone().map_or_else(|| Ok(source()), Err)
    }
}

impl Sources for FakeSources {
    fn place(&self) -> LibraryPlace {
        LibraryPlace {
            directory: "/library".into(),
            uid: 10001,
            gid: 10002,
        }
    }

    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>> {
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(vec![source()])
        };
        Box::pin(async { answer })
    }

    fn add(
        &self,
        fields: LibrarySourceFields,
        by: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        assert_eq!(by.address, std::net::IpAddr::from([192, 0, 2, 1]));
        self.saved.lock().unwrap().push((None, fields));
        Box::pin(async { self.answer() })
    }

    fn change(
        &self,
        id: LibrarySourceId,
        fields: LibrarySourceFields,
        _: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        self.saved.lock().unwrap().push((Some(id), fields));
        Box::pin(async { self.answer() })
    }

    fn remove(&self, id: LibrarySourceId, _: Actor) -> BoxFuture<'_, Result<(), SourceError>> {
        self.removed.lock().unwrap().push(id);
        Box::pin(async { self.answer().map(|_| ()) })
    }

    fn contents(
        &self,
        id: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<SourceContents>, StoreError>> {
        assert_eq!(id.to_string(), SOURCE);
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(self.contents.clone())
        };
        Box::pin(async { answer })
    }

    fn add_games(
        &self,
        id: LibrarySourceId,
        root: String,
        games: Vec<WantedGame>,
        _: Actor,
    ) -> BoxFuture<'_, Result<AddedGames, SourceError>> {
        assert_eq!(id.to_string(), SOURCE);
        let mut wanted = self.wanted.lock().unwrap();
        wanted.extend(games.into_iter().map(|game| (root.clone(), game)));
        let added = self.added.clone().unwrap_or(AddedGames::SourceChanged);
        Box::pin(async { self.answer().map(|_| added) })
    }
}

fn app(sources: &Arc<FakeSources>) -> Router {
    let context = SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "app.example.test", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(table()),
    );
    let registry = built_with(&Services {
        sources: Arc::clone(sources) as Arc<dyn Sources>,
        ..Services::default()
    });
    build_with(registry, context, &AppOptions::default()).into_router()
}

fn submit(app: &Router, method: &str, body: &Value) -> Reply {
    submit_to(app, method, PATH, body)
}

fn submit_to(app: &Router, method: &str, path: &str, body: &Value) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .extension(PeerAddress(SocketAddr::from(([192, 0, 2, 1], 4000))))
        .header("origin", ORIGIN)
        .header("cookie", cookie("admin").1)
        .header("content-type", "application/json");
    let body = Body::from(body.to_string());
    receive(app, request.body(body).unwrap())
}

fn parsed(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).unwrap()
}

#[test]
fn the_list_names_the_library_directory_and_who_reads_it() {
    let read = |away| {
        let sources = FakeSources {
            away,
            ..FakeSources::default()
        };
        call(&app(&Arc::new(sources)), "GET", PATH, Some(cookie("admin")))
    };
    let reply = read(false);
    let expected = json!({
        "libraryDir": "/library", "uid": 10001, "gid": 10002, "sources": [shown()]
    });
    assert_eq!((reply.status, parsed(&reply)), (StatusCode::OK, expected));
    assert_eq!(cache_control(&reply), Some("no-store"));
    assert_eq!(read(true).code(), "not_ready");
}

#[test]
fn a_source_is_added_and_changed_with_name_and_folder() {
    let sources = Arc::new(FakeSources::default());
    let app = app(&sources);
    let mut body = json!({ "name": "Games", "folder": "/library/nas" });
    let saved = json!({ "status": "saved", "source": shown() });
    assert_eq!(parsed(&submit(&app, "POST", &body)), saved);
    body["id"] = json!(SOURCE);
    assert_eq!(parsed(&submit(&app, "PATCH", &body)), saved);
    body["id"] = json!("no-id");
    assert_eq!(submit(&app, "PATCH", &body).code(), "not_found");
    let fields = LibrarySourceFields {
        name: "Games".into(),
        root_path: "/library/nas".into(),
    };
    assert_eq!(
        *sources.saved.lock().unwrap(),
        [
            (None, fields.clone()),
            (LibrarySourceId::parse(SOURCE), fields)
        ]
    );
}

#[test]
fn a_folder_that_cannot_be_a_source_says_why() {
    let answer = |refused| {
        let sources = FakeSources {
            refused: Some(refused),
            ..FakeSources::default()
        };
        let body = json!({ "id": SOURCE, "name": "Games", "folder": "/library/nas" });
        let app = app(&Arc::new(sources));
        let changed = submit(&app, "PATCH", &body);
        let added = submit(
            &app,
            "POST",
            &json!({ "name": "Games", "folder": "/library/nas" }),
        );
        assert_eq!(added.status, changed.status);
        (added.status.as_u16(), parsed(&added))
    };
    for (error, field, code) in [
        (SourceError::InvalidName, "name", "invalid"),
        (
            SourceError::Folder(FolderProblem::Outside),
            "folder",
            "outside",
        ),
        (
            SourceError::Folder(FolderProblem::NotFound),
            "folder",
            "not_found",
        ),
        (
            SourceError::Folder(FolderProblem::NotReadable),
            "folder",
            "not_readable",
        ),
        (
            SourceError::Folder(FolderProblem::NoAnswer),
            "folder",
            "no_answer",
        ),
    ] {
        let (status, body) = answer(error);
        assert_eq!(
            (status, &body["fields"]),
            (400, &json!([{ "field": field, "code": code }]))
        );
    }
    for (obstacle, by) in [
        (Obstacle::Source("Old".into()), "source"),
        (Obstacle::RemovedSource("Old".into()), "removedSource"),
        (Obstacle::Game("Old".into()), "game"),
        (Obstacle::InnerSource("Old".into()), "innerSource"),
    ] {
        assert_eq!(
            answer(SourceError::Blocked(obstacle)),
            (200, json!({ "status": "inUse", "by": by, "name": "Old" }))
        );
    }
    assert_eq!(answer(SourceError::NotFound).0, 404);
    assert_eq!(answer(SourceError::Unavailable).0, 503);
}

#[test]
fn a_source_is_removed_without_an_answer() {
    let remove = |refused, id: &str| {
        let sources = Arc::new(FakeSources {
            refused,
            ..FakeSources::default()
        });
        let path = format!("{PATH}/{id}/archive");
        let reply = call(&app(&sources), "POST", &path, Some(cookie("admin")));
        let removed = sources.removed.lock().unwrap().len();
        (reply.status.as_u16(), removed)
    };
    assert_eq!(remove(None, SOURCE), (204, 1));
    assert_eq!(remove(None, "no-id"), (404, 0));
    assert_eq!(remove(Some(SourceError::NotFound), SOURCE), (404, 1));
    assert_eq!(remove(Some(SourceError::Unavailable), SOURCE), (503, 1));
}

#[test]
fn the_folders_of_a_source_are_listed_with_its_state() {
    let look = |away, contents| {
        let sources = FakeSources {
            away,
            contents,
            ..FakeSources::default()
        };
        let path = format!("{PATH}/{SOURCE}/folders");
        call(
            &app(&Arc::new(sources)),
            "GET",
            &path,
            Some(cookie("admin")),
        )
    };
    let contents = |state| SourceContents {
        state,
        free: vec![FreeFolder {
            folder: "Half_Life".into(),
            name: "Half Life".into(),
            archived: false,
        }],
        missing: vec![KnownFolder {
            game: GameId::parse(GAME).unwrap(),
            folder: "portal".into(),
            name: "Portal".into(),
            archived: false,
        }],
        skipped: 2,
        names: vec!["Doom".into()],
    };
    for (state, word) in [
        (SourceState::Ready, "ready"),
        (SourceState::Empty, "empty"),
        (SourceState::Problem(FolderProblem::Outside), "outside"),
        (SourceState::Problem(FolderProblem::NotFound), "notFound"),
        (
            SourceState::Problem(FolderProblem::NotReadable),
            "notReadable",
        ),
        (SourceState::Problem(FolderProblem::NoAnswer), "noAnswer"),
    ] {
        assert_eq!(
            parsed(&look(false, Some(contents(state)))),
            json!({
                "state": word,
                "folders": [{ "folder": "Half_Life", "name": "Half Life", "removed": false }],
                "missing": [{ "id": GAME, "name": "Portal", "folder": "portal" }],
                "skipped": 2,
                "names": ["Doom"]
            })
        );
    }
    assert_eq!(look(false, None).code(), "not_found");
    assert_eq!(look(true, None).code(), "not_ready");
    let app = app(&Arc::new(FakeSources::default()));
    let unknown = format!("{PATH}/no-id/folders");
    let reply = call(&app, "GET", &unknown, Some(cookie("admin")));
    assert_eq!(reply.code(), "not_found");
}

#[test]
fn sources_are_for_administrators_only() {
    let sources = Arc::new(FakeSources::default());
    let app = app(&sources);
    for (method, path) in [
        ("GET", PATH.to_owned()),
        ("GET", "/api/v1/admin/library".to_owned()),
        ("POST", PATH.to_owned()),
        ("PATCH", PATH.to_owned()),
        ("POST", format!("{PATH}/{SOURCE}/archive")),
        ("GET", format!("{PATH}/{SOURCE}/folders")),
        ("POST", format!("{PATH}/{SOURCE}/games")),
        ("POST", format!("/api/v1/admin/game/{GAME}/archive")),
    ] {
        assert_eq!(call(&app, method, &path, None).status.as_u16(), 401);
        let user = call(&app, method, &path, Some(cookie("user")));
        assert_eq!(user.status.as_u16(), 403, "{method} {path}");
    }
    assert!(sources.saved.lock().unwrap().is_empty());
    assert!(sources.removed.lock().unwrap().is_empty());
}

#[test]
fn folders_become_games_and_each_has_an_outcome() {
    let add = |added, refused| {
        let sources = Arc::new(FakeSources {
            added,
            refused,
            ..FakeSources::default()
        });
        let body = json!({ "folder": "/library", "games": [
            { "folder": "Half_Life", "name": "Half Life" }, { "folder": "../etc", "name": "X" }
        ] });
        let path = format!("{PATH}/{SOURCE}/games");
        let reply = submit_to(&app(&sources), "POST", &path, &body);
        (reply, sources.wanted.lock().unwrap().clone())
    };
    let outcomes = vec![
        FolderOutcome::Added,
        FolderOutcome::Restored,
        FolderOutcome::AlreadyThere,
        FolderOutcome::NotFound,
    ];
    let (reply, wanted) = add(Some(AddedGames::Added(outcomes)), None);
    assert_eq!(
        parsed(&reply),
        json!({ "status": "added", "outcomes": ["added", "restored", "alreadyThere", "notFound"] })
    );
    let game = |folder: &str, name: &str| {
        let game = WantedGame {
            folder: folder.into(),
            name: name.into(),
        };
        ("/library".to_owned(), game)
    };
    assert_eq!(
        wanted,
        [game("Half_Life", "Half Life"), game("../etc", "X")]
    );
    let (reply, _) = add(Some(AddedGames::SourceChanged), None);
    assert_eq!(parsed(&reply), json!({ "status": "sourceChanged" }));
    for (error, status, fields) in [
        (
            SourceError::InvalidName,
            400,
            json!([{ "field": "games", "code": "invalid_name" }]),
        ),
        (
            SourceError::Folder(FolderProblem::NoAnswer),
            400,
            json!([{ "field": "folder", "code": "no_answer" }]),
        ),
        (SourceError::NotFound, 404, Value::Null),
        (SourceError::Unavailable, 503, Value::Null),
    ] {
        let (reply, _) = add(None, Some(error));
        assert_eq!(reply.status.as_u16(), status);
        assert_eq!(parsed(&reply)["fields"], fields);
    }
}

/// Knows one game and remembers what was asked.
#[derive(Default)]
struct OneGame {
    away: bool,
    asked: Mutex<Vec<GameQuery>>,
}

impl Games for OneGame {
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>> {
        self.asked.lock().unwrap().push(query);
        let game = ListedGame {
            id: GameId::parse(GAME).unwrap(),
            name: "Half Life".into(),
            source: LibrarySourceId::parse(SOURCE).unwrap(),
            source_name: "Games".into(),
            folder: "Half_Life".into(),
            added_at: 1_767_225_600_123_456,
        };
        let page = GamePage {
            games: vec![game],
            total: 230,
        };
        let answer = if self.away {
            Err(StoreError::Unavailable)
        } else {
            Ok(page)
        };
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
