// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sources of the library: one per folder, and none is lost with its games.

use std::collections::BTreeSet;

use server_db::domain::ports::library::{
    GameFilter, GameScope, GameSort, ListWindow, SortDirection,
};
use server_db::domain::ports::sources::{
    AddedGames, FolderOutcome, ListedSource, Obstacle, SavedSource, SourceStore, WantedGame,
};

use super::*;

fn fields(name: &str, root: &str) -> LibrarySourceFields {
    LibrarySourceFields {
        name: name.into(),
        root_path: root.into(),
    }
}

async fn add(test: &TestDb, name: &str, root: &str) -> SavedSource {
    test.db.add_source(&fields(name, root)).await.expect("add")
}

async fn change(test: &TestDb, id: LibrarySourceId, name: &str, root: &str) -> SavedSource {
    let fields = fields(name, root);
    test.db.change_source(id, &fields).await.expect("change")
}

fn saved(answer: SavedSource) -> ListedSource {
    let SavedSource::Saved(source) = answer else {
        panic!("not saved: {answer:?}");
    };
    source
}

fn blocked(obstacle: fn(String) -> Obstacle, name: &str) -> SavedSource {
    SavedSource::Blocked(obstacle(name.into()))
}

/// Name, folder and number of games of every source.
async fn listed(test: &TestDb) -> Vec<(String, String, u64)> {
    let sources = test.db.sources().await.expect("list");
    sources
        .into_iter()
        .map(|source| (source.name, source.root, source.games))
        .collect()
}

fn row(name: &str, root: &str, games: u64) -> (String, String, u64) {
    (name.into(), root.into(), games)
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_folder_has_one_source_however_often_it_is_entered() {
    let test = TestDb::migrated().await;
    let (first, second) = tokio::join!(
        add(&test, "First", "/library"),
        add(&test, "Second", "/library")
    );
    let mut answers = [first, second];
    answers.sort_by_key(|answer| matches!(answer, SavedSource::Blocked(_)));
    let [won, lost] = answers;
    let won = saved(won);
    assert_eq!(lost, blocked(Obstacle::Source, &won.name));
    assert_eq!((won.root.as_str(), won.games), ("/library", 0));

    let nas = saved(add(&test, "Disk", "/library/nas").await);
    assert_eq!(
        listed(&test).await,
        [
            row("Disk", "/library/nas", 0),
            row(&won.name, "/library", 0)
        ]
    );
    assert_eq!(
        change(&test, nas.id, "Disk", "/library").await,
        blocked(Obstacle::Source, &won.name)
    );
    let renamed = saved(change(&test, nas.id, "Big disk", "/library/nas").await);
    assert_eq!((renamed.id, renamed.name.as_str()), (nas.id, "Big disk"));
    assert_eq!(
        change(&test, source(UNKNOWN), "None", "/library/none").await,
        SavedSource::NotFound
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_removed_source_comes_back_with_its_games() {
    let test = with_relationships().await;
    let everything = archive::contents(&test, archive::ARCHIVE_STATE).await;
    assert_eq!(test.db.remove_source(source(SOURCE)).await, Ok(Some(2)));
    assert_eq!(test.db.remove_source(source(SOURCE)).await, Ok(None));
    assert!(listed(&test).await.is_empty());
    assert_eq!(test.db.known_source(source(SOURCE)).await, Ok(None));
    assert_eq!(
        test.db
            .game(game(GAME), unrestricted(Archived::Hidden))
            .await,
        Ok(None)
    );
    assert_eq!(
        change(&test, source(SOURCE), "Library", "/library").await,
        SavedSource::NotFound
    );

    // Its folder cannot be given to another source, so nothing is mixed up.
    let other = saved(add(&test, "Other", "/other").await);
    assert_eq!(
        change(&test, other.id, "Other", "/library").await,
        blocked(Obstacle::RemovedSource, "Library")
    );
    assert_eq!(test.db.is_removed("/library").await, Ok(true));
    assert_eq!(test.db.is_removed("/other").await, Ok(false));
    assert_eq!(test.db.remove_source(other.id).await, Ok(Some(0)));

    let back = saved(add(&test, "Library", "/library").await);
    assert_eq!((back.id, back.games), (source(SOURCE), 2));
    assert_eq!(
        archive::contents(&test, archive::ARCHIVE_STATE).await,
        everything
    );
    let details = test
        .db
        .game(game(GAME), unrestricted(Archived::Hidden))
        .await;
    let details = details.expect("read").expect("the game is back");
    assert!(details.game.entry_version > 0);

    // The new name counts.
    assert_eq!(test.db.remove_source(source(SOURCE)).await, Ok(Some(2)));
    assert_eq!(saved(add(&test, "New", "/library").await).name, "New");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_a_source_that_never_had_a_game_is_deleted() {
    let test = with_relationships().await;
    let empty = saved(add(&test, "Mistake", "/mistake").await);
    assert_eq!(test.db.remove_source(empty.id).await, Ok(Some(0)));
    assert_eq!(test.db.is_removed("/mistake").await, Ok(false));
    assert_eq!(test.number("SELECT count(*) FROM library_sources").await, 1);

    // All of its games are removed, but they still exist.
    for id in [GAME, EMULATOR] {
        archive(&test, ArchivableRecord::Game(game(id))).await;
    }
    assert_eq!(listed(&test).await, [row("Library", "/library", 0)]);
    assert_eq!(test.db.remove_source(source(SOURCE)).await, Ok(Some(0)));
    assert_eq!(test.db.is_removed("/library").await, Ok(true));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_game_and_what_is_in_it_cannot_be_a_source() {
    let test = with_relationships().await;
    for root in ["/library/game", "/library/game/data/deep"] {
        assert_eq!(
            add(&test, "Inner", root).await,
            blocked(Obstacle::Game, "Game"),
            "{root}"
        );
    }
    // Neither a similar name nor a wildcard of the database is that folder.
    for root in ["/library/game2", "/library/gam_", "/library/%", "/library"] {
        let answer = add(&test, root, root).await;
        let expected = root != "/library";
        assert_eq!(matches!(answer, SavedSource::Saved(_)), expected, "{root}");
    }
    let moved = listed(&test).await.len();
    assert_eq!(moved, 4);

    // The games move along with their own source.
    saved(change(&test, source(SOURCE), "Library", "/library/game/inside").await);
    saved(change(&test, source(SOURCE), "Library", "/").await);
    assert_eq!(
        add(&test, "Inner", "/emu/data").await,
        blocked(Obstacle::Game, "Emulator")
    );
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    let inner = saved(add(&test, "Inner", "/emu/data").await);

    // A game that arrived later keeps a removed source away as well.
    let mut transaction = begin(&test).await;
    let found = transaction.create_game(&new_game(inner.id, "found")).await;
    found.expect("a game in the inner source");
    transaction.commit().await.expect("commit");
    assert_eq!(test.db.remove_source(inner.id).await, Ok(Some(1)));
    restore(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    assert_eq!(
        add(&test, "Inner", "/emu/data").await,
        blocked(Obstacle::Game, "Emulator")
    );
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    assert_eq!(saved(add(&test, "Inner", "/emu/data").await).games, 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn no_game_comes_to_lie_where_another_source_is() {
    let test = with_relationships().await;
    test.db.remove_source(source(SOURCE)).await.expect("remove");
    let inner = saved(add(&test, "Inner", "/library/game/data").await);
    assert_eq!(
        add(&test, "Library", "/library").await,
        blocked(Obstacle::InnerSource, "Inner")
    );
    saved(change(&test, inner.id, "Inner", "/library/games").await);
    saved(add(&test, "Library", "/library").await);

    // The same when the games move there.
    saved(change(&test, inner.id, "Inner", "/new/emu").await);
    assert_eq!(
        change(&test, source(SOURCE), "Library", "/new").await,
        blocked(Obstacle::InnerSource, "Inner")
    );
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    saved(change(&test, source(SOURCE), "Library", "/new").await);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_source_knows_its_games_and_the_other_sources() {
    let test = with_relationships().await;
    let nas = saved(add(&test, "Disk", "/library/nas").await);
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    let known = test.db.known_source(source(SOURCE)).await;
    let known = known.expect("read").expect("the source exists");
    assert_eq!(known.root, "/library");
    assert_eq!(known.other_roots, ["/library/nas"]);
    let games: Vec<_> = known
        .games
        .iter()
        .map(|game| (game.folder.as_str(), game.name.as_str(), game.archived))
        .collect();
    assert_eq!(games, [("emu", "Emulator", true), ("game", "Game", false)]);

    let known = test.db.known_source(nas.id).await.expect("read");
    let known = known.expect("the source exists");
    assert_eq!(
        (known.games, known.other_roots),
        (vec![], vec!["/library".into()])
    );
    test.db.remove_source(source(SOURCE)).await.expect("remove");
    let known = test.db.known_source(nas.id).await.expect("read");
    assert!(known.expect("the source exists").other_roots.is_empty());
}

fn wanted(folders: &[&str]) -> Vec<WantedGame> {
    let games = folders.iter().map(|folder| WantedGame {
        folder: (*folder).into(),
        name: format!("Name of {folder}"),
    });
    games.collect()
}

async fn add_games(test: &TestDb, root: &str, folders: &[&str]) -> AddedGames {
    let games = wanted(folders);
    let added = test.db.add_games(source(SOURCE), root, &games);
    added.await.expect("add games")
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_folder_becomes_one_game_however_often_it_is_added() {
    use FolderOutcome::{Added, AlreadyThere, Restored};
    let test = with_relationships().await;
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    let (first, second) = tokio::join!(
        add_games(&test, "/library", &["a", "b", "game", "emu"]),
        add_games(&test, "/library", &["b", "a", "c", "c"])
    );
    let (AddedGames::Added(first), AddedGames::Added(second)) = (first, second) else {
        panic!("the source is there");
    };
    assert_eq!(&first[2..], [AlreadyThere, Restored]);
    assert_eq!(&second[2..], [Added, AlreadyThere]);
    // Whichever came first added both.
    let (won, lost) = if first[0] == Added {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(
        (&won[..2], &lost[..2]),
        (&[Added; 2][..], &[AlreadyThere; 2][..])
    );
    assert_eq!(listed(&test).await, [row("Library", "/library", 5)]);

    // Whoever got no answer sends the same again.
    let again = add_games(&test, "/library", &["a", "b", "c", "emu"]).await;
    assert_eq!(again, AddedGames::Added(vec![AlreadyThere; 4]));
    let known = test.db.known_source(source(SOURCE)).await;
    let known = known.expect("read").expect("the source exists");
    let names: Vec<_> = known.games.iter().map(|game| game.name.as_str()).collect();
    let expected = ["Name of a", "Name of b", "Name of c", "Emulator", "Game"];
    assert_eq!(names, expected);
    let names: BTreeSet<_> = known.names.iter().map(String::as_str).collect();
    assert_eq!(names, BTreeSet::from(expected));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn no_game_is_added_to_a_source_that_has_changed() {
    let test = with_relationships().await;
    assert_eq!(
        add_games(&test, "/old", &["a"]).await,
        AddedGames::SourceChanged
    );
    saved(add(&test, "Disk", "/library/disks/nas").await);
    assert_eq!(
        add_games(&test, "/library", &["disks", "disks2"]).await,
        AddedGames::Added(vec![FolderOutcome::NotFound, FolderOutcome::Added])
    );
    test.db.remove_source(source(SOURCE)).await.expect("remove");
    assert_eq!(
        add_games(&test, "/library", &["a"]).await,
        AddedGames::SourceChanged
    );
    let unknown = test.db.add_games(source(UNKNOWN), "/library", &[]).await;
    assert_eq!(unknown, Ok(AddedGames::SourceChanged));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_large_collection_is_added_in_one_go() {
    let test = TestDb::migrated().await;
    let library = saved(add(&test, "Library", "/library").await);
    let folders: Vec<String> = (0..3000).map(|number| format!("Game {number}")).collect();
    let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
    let started = std::time::Instant::now();
    let games = wanted(&folders);
    let added = test.db.add_games(library.id, "/library", &games).await;
    assert_eq!(
        added,
        Ok(AddedGames::Added(vec![FolderOutcome::Added; 3000]))
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(listed(&test).await, [row("Library", "/library", 3000)]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn games_are_listed_for_one_source() {
    let test = with_relationships().await;
    let disk = saved(add(&test, "Disk", "/disk").await);
    let games = wanted(&["b", "a"]);
    let added = test.db.add_games(disk.id, "/disk", &games);
    added.await.expect("add games");
    let scope = GameScope {
        archived: Archived::Hidden,
        restricted_for: None,
    };
    for (library_source, expected) in [
        (None, vec!["Emulator", "Game", "Name of a", "Name of b"]),
        (Some(disk.id), vec!["Name of a", "Name of b"]),
        (Some(source(SOURCE)), vec!["Emulator", "Game"]),
        (Some(source(UNKNOWN)), vec![]),
    ] {
        let filter = GameFilter {
            library_source,
            ..GameFilter::default()
        };
        let (sort, window) = (GameSort::Name, ListWindow::new(0, 50));
        let list = test
            .db
            .games(scope, &filter, sort, SortDirection::Ascending, window);
        let list = list.await.expect("list");
        let names: Vec<_> = list
            .games
            .iter()
            .map(|game| game.fields.name.as_str())
            .collect();
        assert_eq!(names, expected);
        assert_eq!(list.total, expected.len() as u64);
    }
}
