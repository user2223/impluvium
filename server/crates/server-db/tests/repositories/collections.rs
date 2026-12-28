// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library and the collections of accounts.

use server_db::domain::ports::catalog::{CardOrder, CardQuery, Viewer};
use server_db::domain::ports::collections::{
    CollectionName, Collections, ListSummary, OwnList, OwnLists,
};
use server_db::domain::ports::library::ListWindow;
use server_db::domain::principal::Role;
use server_db::domain::record_id::{CollectionId, UserId};

use super::*;

/// May see every game.
const FREE: u8 = 1;
/// One of its groups bans PEGI 18.
const CHILD: u8 = 3;

const ADULT: &str = "30000000-0000-0000-0000-000000000001";
const FOR_ALL: &str = "30000000-0000-0000-0000-000000000002";
const UNRATED: &str = "30000000-0000-0000-0000-000000000003";
const ALSO_FOR_ALL: &str = "30000000-0000-0000-0000-000000000004";
const REMOVED: &str = "30000000-0000-0000-0000-000000000010";
const SOURCE_REMOVED: &str = "30000000-0000-0000-0000-000000000011";

const EVERYTHING: CardQuery = CardQuery {
    name: None,
    order: CardOrder::Name,
    window: ListWindow::new(0, 50),
};

async fn with_games() -> TestDb {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("../fixtures/model/game-list.sql")).await;
    test
}

fn viewer(number: u8, role: Role) -> Viewer {
    let id = format!("10000000-0000-0000-0000-00000000000{number}");
    Viewer::new(UserId::parse(&id).expect("a user id"), role)
}

fn user(number: u8) -> Viewer {
    viewer(number, Role::User)
}

async fn collection(test: &TestDb, owner: Viewer, name: &str) -> CollectionId {
    let name = CollectionName::parse(name).expect("a name");
    test.db.create(owner, name).await.expect("create")
}

async fn add(test: &TestDb, viewer: Viewer, list: OwnList, id: &str) -> bool {
    test.db.add(viewer, list, game(id)).await.expect("add")
}

async fn lists(test: &TestDb, viewer: Viewer, id: &str) -> OwnLists {
    let lists = test.db.lists(viewer, Some(game(id))).await;
    lists.expect("read the lists")
}

/// The games of a list in the order of their names, and how many it has.
async fn shown(test: &TestDb, viewer: Viewer, list: OwnList) -> Option<(Vec<GameId>, u64)> {
    let games = Collections::games(&test.db, viewer, list, EVERYTHING).await;
    let cards = games.expect("read the list")?.cards;
    Some((
        cards.games.iter().map(|card| card.id).collect(),
        cards.total,
    ))
}

const fn summary(games: u64, holds_game: bool) -> ListSummary {
    ListSummary { games, holds_game }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn hidden_games_stay_in_a_list_without_being_seen() {
    let test = with_games().await;
    let (child, library) = (user(CHILD), OwnList::Library);
    assert_eq!(shown(&test, child, library).await, Some((vec![], 0)));
    for id in [ADULT, UNRATED, REMOVED, SOURCE_REMOVED, UNKNOWN] {
        assert!(!add(&test, child, library, id).await, "{id}");
    }
    assert_eq!(test.number("SELECT count(*) FROM collections").await, 0);

    for id in [FOR_ALL, ALSO_FOR_ALL] {
        assert!(add(&test, child, library, id).await, "{id}");
    }
    // The same account, while it was an administrator.
    let before = viewer(CHILD, Role::Admin);
    assert!(add(&test, before, library, ADULT).await);
    let both = vec![game(FOR_ALL), game(ALSO_FOR_ALL)];
    assert_eq!(
        shown(&test, child, library).await,
        Some((both.clone(), 2)),
        "a banned game is neither listed nor counted"
    );
    assert_eq!(lists(&test, child, ADULT).await.library, summary(2, false));
    assert_eq!(lists(&test, before, ADULT).await.library, summary(3, true));

    // Removing the game or its source hides it, and nothing else.
    for record in [
        ArchivableRecord::Game(game(FOR_ALL)),
        ArchivableRecord::LibrarySource(source(SOURCE)),
    ] {
        assert_eq!(archive(&test, record).await, Change::Changed);
        assert_eq!(
            lists(&test, child, FOR_ALL).await.library.games,
            u64::from(record == ArchivableRecord::Game(game(FOR_ALL)))
        );
        assert_eq!(restore(&test, record).await, Change::Changed);
        assert_eq!(shown(&test, child, library).await, Some((both.clone(), 2)));
    }

    let query = CardQuery {
        name: Some("100%".into()),
        ..EVERYTHING
    };
    let found = Collections::games(&test.db, child, library, query).await;
    let found = found.expect("read").expect("the library");
    assert_eq!((found.name, found.cards.total), (None, 1));
    assert_eq!(found.cards.games[0].id, game(ALSO_FOR_ALL));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn nobody_reaches_a_list_of_somebody_else() {
    let test = with_games().await;
    let owner = user(FREE);
    let id = collection(&test, owner, "To play").await;
    assert!(add(&test, owner, OwnList::Library, ADULT).await);
    assert!(add(&test, owner, OwnList::Collection(id), ADULT).await);
    let library = test
        .text_column("SELECT id::text FROM collections WHERE kind = 'library'")
        .await;
    let library = CollectionId::parse(&library[0]).expect("a collection id");
    let everything = archive::contents(&test, &[]).await;

    // An administrator has no other way either, and the owner cannot use the id of the library.
    for (viewer, id) in [
        (user(2), id),
        (viewer(2, Role::Admin), id),
        (viewer(2, Role::Admin), library),
        (owner, library),
        (owner, CollectionId::parse(UNKNOWN).expect("an id")),
    ] {
        let list = OwnList::Collection(id);
        assert_eq!(shown(&test, viewer, list).await, None);
        assert!(!add(&test, viewer, list, FOR_ALL).await);
        assert_eq!(test.db.remove(viewer, list, game(ADULT)).await, Ok(false));
        assert_eq!(test.db.delete(viewer, id).await, Ok(false));
    }
    let nothing = lists(&test, viewer(2, Role::Admin), ADULT).await;
    assert_eq!(nothing, OwnLists::default());
    assert_eq!(archive::contents(&test, &[]).await, everything);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn two_first_games_at_once_share_one_library() {
    let test = with_games().await;
    let (owner, library) = (user(FREE), OwnList::Library);
    let (first, second) = tokio::join!(
        add(&test, owner, library, FOR_ALL),
        add(&test, owner, library, ALSO_FOR_ALL)
    );
    assert!(first && second);
    assert!(
        add(&test, owner, library, FOR_ALL).await,
        "a request may be repeated"
    );
    assert_eq!(test.number("SELECT count(*) FROM collections").await, 1);
    assert_eq!(
        shown(&test, owner, library).await,
        Some((vec![game(FOR_ALL), game(ALSO_FOR_ALL)], 2))
    );
    for _ in 0..2 {
        assert_eq!(
            test.db.remove(owner, library, game(FOR_ALL)).await,
            Ok(true)
        );
        assert_eq!(
            lists(&test, owner, FOR_ALL).await.library,
            summary(1, false)
        );
    }
    let nobody = test.db.remove(user(2), library, game(FOR_ALL)).await;
    assert_eq!(nobody, Ok(true), "an empty library needs no change");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_deleted_collection_takes_no_game_with_it() {
    let test = with_games().await;
    let child = user(CHILD);
    let other = collection(&test, child, "Second").await;
    let id = collection(&test, child, "First").await;
    let twin = collection(&test, child, " First ").await;
    let list = OwnList::Collection(id);
    assert!(add(&test, child, list, FOR_ALL).await);
    assert!(add(&test, viewer(CHILD, Role::Admin), list, ADULT).await);
    let own = lists(&test, child, FOR_ALL).await.collections;
    let (names, ids): (Vec<_>, Vec<_>) = own.iter().map(|own| (own.name.as_str(), own.id)).unzip();
    assert_eq!(names, ["First", "First", "Second"]);
    assert_eq!(ids[2], other);
    for own in own {
        assert_eq!(own.summary, summary(u64::from(own.id == id), own.id == id));
    }
    let named = Collections::games(&test.db, child, list, EVERYTHING).await;
    let named = named.expect("read").expect("a collection");
    assert_eq!(named.name.as_deref(), Some("First"));

    // Somebody adds a game in another window. The deletion waits and then has it as well.
    let games = test.number("SELECT count(*) FROM games").await;
    let mut adding = test.db.pool().begin().await.expect("begin");
    let entry = format!("INSERT INTO collection_entries VALUES ('{id}', '{ALSO_FOR_ALL}')");
    sqlx::query(sqlx::AssertSqlSafe(entry))
        .execute(&mut *adding)
        .await
        .expect("add");
    {
        let mut deleting = std::pin::pin!(test.db.delete(child, id));
        archive::assert_waits(deleting.as_mut()).await;
        adding.commit().await.expect("commit");
        assert_eq!(deleting.await, Ok(true));
    }
    assert_eq!(
        test.number("SELECT count(*) FROM collection_entries").await,
        0,
        "the hidden game is gone from it as well"
    );
    assert_eq!(test.number("SELECT count(*) FROM games").await, games);
    assert_eq!(shown(&test, child, list).await, None);
    assert_eq!(test.db.delete(child, id).await, Ok(false));

    // The other way round there is no collection any more once the game may go in.
    let mut deleting = test.db.pool().begin().await.expect("begin");
    let deletion = format!("DELETE FROM collections WHERE id = '{twin}'");
    sqlx::query(sqlx::AssertSqlSafe(deletion))
        .execute(&mut *deleting)
        .await
        .expect("delete");
    let list = OwnList::Collection(twin);
    let mut adding = std::pin::pin!(test.db.add(child, list, game(FOR_ALL)));
    archive::assert_waits(adding.as_mut()).await;
    deleting.commit().await.expect("commit");
    assert_eq!(adding.await, Ok(false));
}
