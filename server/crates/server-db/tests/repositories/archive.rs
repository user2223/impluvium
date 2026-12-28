// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Archiving, restoring and disabling: what they hide, and that they keep
//! everything else.

use server_db::domain::ports::library::{AddedGame, GameDetails};
use server_db::domain::record_id::UserId;
use sqlx::AssertSqlSafe;

use super::*;

pub(super) const ADA: &str = "10000000-0000-0000-0000-000000000001";
pub(super) const BELA: &str = "10000000-0000-0000-0000-000000000002";

/// Gives the second user as much to lose as the first.
const MORE_USER_DATA: &str = "
INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility, owner_user_id) VALUES
    ('50000000-0000-0000-0000-000000000006', sha256('save three'::bytea), 10, 'application/octet-stream',
        'save_revision', 'owner', '10000000-0000-0000-0000-000000000002'),
    ('50000000-0000-0000-0000-000000000007', sha256('screen two'::bytea), 10, 'image/png',
        'screenshot', 'owner', '10000000-0000-0000-0000-000000000002');
INSERT INTO save_slot_revisions (slot_id, seq, user_id, object_id, checksum)
VALUES ('60000000-0000-0000-0000-000000000002', 0, '10000000-0000-0000-0000-000000000002',
        '50000000-0000-0000-0000-000000000006', sha256('save three'::bytea));
INSERT INTO playtime (game_id, user_id, seconds, updated_at)
VALUES ('30000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000002', 60, now());
INSERT INTO screenshots (id, game_id, user_id, object_id, private)
VALUES ('70000000-0000-0000-0000-000000000002', '30000000-0000-0000-0000-000000000001',
        '10000000-0000-0000-0000-000000000002', '50000000-0000-0000-0000-000000000007', true);
INSERT INTO collection_entries (collection_id, game_id) VALUES
    ('80000000-0000-0000-0000-000000000001', '30000000-0000-0000-0000-000000000001'),
    ('80000000-0000-0000-0000-000000000004', '30000000-0000-0000-0000-000000000001');
";

pub(super) async fn with_user_data() -> TestDb {
    let test = with_relationships().await;
    run_model_fixture(&test, MORE_USER_DATA).await;
    test
}

/// The columns that archiving, restoring and disabling may change.
pub(super) const ARCHIVE_STATE: &[(&str, &str)] = &[
    ("library_sources", "archived_at,updated_at"),
    ("games", "archived_at,updated_at,entry_version"),
    ("versions", "archived_at,updated_at"),
];
const ACCOUNT_STATE: &[(&str, &str)] = &[
    ("users", "disabled_at,updated_at,revocation_version"),
    ("sessions", "revoked_at"),
    ("api_tokens", "revoked_at"),
];

/// Every row of every table, without the given columns of the given tables.
pub(super) async fn contents(
    test: &TestDb,
    except: &[(&str, &str)],
) -> BTreeMap<String, Vec<String>> {
    let tables = test
        .text_column("SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY 1")
        .await;
    let mut contents = BTreeMap::new();
    for table in tables {
        let without = except.iter().find(|(name, _)| *name == table);
        let without = without.map_or("", |(_, columns)| columns);
        let rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
            "SELECT (to_jsonb(t) - '{{{without}}}'::text[])::text FROM \"{table}\" t ORDER BY 1"
        )))
        .fetch_all(test.db.pool())
        .await
        .expect("read a table");
        contents.insert(table, rows);
    }
    contents
}

async fn details(test: &TestDb, archived: Archived) -> Option<GameDetails> {
    test.db
        .game(game(GAME), unrestricted(archived))
        .await
        .expect("read")
}

async fn entry_versions(test: &TestDb) -> Vec<u64> {
    let mut versions = Vec::new();
    for id in [GAME, EMULATOR] {
        let details = test
            .db
            .game(game(id), unrestricted(Archived::Included))
            .await;
        versions.push(details.expect("read").expect("a game").game.entry_version);
    }
    versions
}

/// Checks that a step waits for another transaction.
pub(super) async fn assert_waits(step: impl Future) {
    let waited = tokio::time::timeout(Duration::from_millis(200), step).await;
    assert!(waited.is_err(), "the step must wait");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn archiving_and_restoring_keep_all_data() {
    let test = with_user_data().await;
    let before = contents(&test, ARCHIVE_STATE).await;
    assert!(before["playtime"].len() == 2 && before["screenshots"].len() == 2);
    for (record, unknown, table) in [
        (
            version_record(),
            ArchivableRecord::Version(version(UNKNOWN)),
            "versions",
        ),
        (
            game_record(),
            ArchivableRecord::Game(game(UNKNOWN)),
            "games",
        ),
        (
            source_record(),
            ArchivableRecord::LibrarySource(source(UNKNOWN)),
            "library_sources",
        ),
    ] {
        assert_eq!(archive(&test, unknown).await, Change::NotFound);
        assert_eq!(restore(&test, unknown).await, Change::NotFound);
        assert_eq!(restore(&test, record).await, Change::Unchanged, "{table}");
        assert_eq!(archive(&test, record).await, Change::Changed, "{table}");
        let archived = contents(&test, &[]).await;
        assert_eq!(archive(&test, record).await, Change::Unchanged, "{table}");
        assert_eq!(
            contents(&test, &[]).await,
            archived,
            "archiving {table} twice changes nothing"
        );
        assert_eq!(contents(&test, ARCHIVE_STATE).await, before, "{table}");
        assert_eq!(restore(&test, record).await, Change::Changed, "{table}");
        assert_eq!(contents(&test, ARCHIVE_STATE).await, before, "{table}");
    }
    assert_eq!(
        test.number(
            "SELECT (SELECT count(archived_at) FROM library_sources) \
                + (SELECT count(archived_at) FROM games) + (SELECT count(archived_at) FROM versions)"
        )
        .await,
        0
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn restoring_a_parent_keeps_its_children_archived() {
    let test = with_relationships().await;
    let visible_versions = || async {
        let versions = test.db.game_versions(game(GAME), Archived::Hidden).await;
        versions
            .expect("read")
            .map(|versions| versions.iter().map(|row| row.id).collect::<Vec<_>>())
    };
    for record in [version_record(), game_record(), source_record()] {
        assert_eq!(archive(&test, record).await, Change::Changed);
    }
    assert_eq!(restore(&test, source_record()).await, Change::Changed);
    assert_eq!(visible_versions().await, None, "the game is still archived");
    assert_eq!(restore(&test, game_record()).await, Change::Changed);
    assert_eq!(visible_versions().await, Some(vec![version(SETUP_VERSION)]));

    // A restored record waits for the ones above it.
    assert_eq!(archive(&test, source_record()).await, Change::Changed);
    assert_eq!(restore(&test, version_record()).await, Change::Changed);
    assert_eq!(visible_versions().await, None);
    assert_eq!(restore(&test, source_record()).await, Change::Changed);
    assert_eq!(
        visible_versions().await,
        Some(vec![version(VERSION), version(SETUP_VERSION)])
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_game_that_appears_or_disappears_has_a_new_entry_version() {
    let test = with_relationships().await;
    for (record, expected) in [
        (version_record(), [0, 0]),
        (game_record(), [1, 0]),
        (source_record(), [1, 1]),
    ] {
        let before = entry_versions(&test).await;
        archive(&test, record).await;
        let archived = entry_versions(&test).await;
        archive(&test, record).await;
        assert_eq!(entry_versions(&test).await, archived);
        restore(&test, record).await;
        let restored = entry_versions(&test).await;
        for (index, step) in expected.into_iter().enumerate() {
            assert_eq!(archived[index], before[index] + step, "{record:?}");
            assert_eq!(restored[index], archived[index] + step, "{record:?}");
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn adding_an_archived_game_again_brings_the_same_one_back() {
    let test = with_user_data().await;
    let original = details(&test, Archived::Hidden).await.expect("a game");
    let before = contents(&test, ARCHIVE_STATE).await;
    let found_again = new_game(source(SOURCE), "game");
    assert_ne!(found_again.fields, original.game.fields);
    archive(&test, version_record()).await;
    archive(&test, game_record()).await;

    let identity = ImportedIdentity {
        id: game(UNKNOWN),
        created_at: PAST,
        updated_at: PAST,
    };
    let mut import = test.db.begin_import().await.expect("a transaction");
    assert_eq!(
        import.game(identity, &found_again).await,
        Err(StoreError::Duplicate),
        "a record with its own id does not turn into another one"
    );
    drop(import);

    let mut transaction = begin(&test).await;
    let added = transaction.create_game(&found_again).await;
    assert_eq!(added, Ok(AddedGame::Restored(game(GAME))));
    let other = transaction
        .create_game(&new_game(source(SOURCE), "other"))
        .await
        .expect("add a game at a free path");
    assert!(matches!(other, AddedGame::Created(id) if id != game(GAME)));
    drop(transaction);
    assert_eq!(details(&test, Archived::Hidden).await, None);

    let mut transaction = begin(&test).await;
    let added = transaction.create_game(&found_again).await;
    assert_eq!(added.map(AddedGame::id), Ok(game(GAME)));
    transaction.commit().await.expect("commit");
    let restored = details(&test, Archived::Hidden).await.expect("a game");
    assert_eq!(restored.game.fields, original.game.fields);
    assert_eq!(restored.game.entry_version, original.game.entry_version + 2);
    assert!(restored.game.updated_at > original.game.updated_at);
    assert_eq!(restored.platforms, [1], "the version is still archived");
    let after = contents(&test, ARCHIVE_STATE).await;
    assert_eq!(after, before);

    let mut transaction = begin(&test).await;
    assert_eq!(
        transaction.create_game(&found_again).await,
        Err(StoreError::Duplicate)
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn of_two_concurrent_restorations_only_one_counts() {
    let test = with_relationships().await;
    let start = entry_versions(&test).await[0];

    archive(&test, game_record()).await;
    let (mut first, mut second) = (begin(&test).await, begin(&test).await);
    assert_eq!(first.restore(game_record()).await, Ok(Change::Changed));
    {
        let mut waiting = std::pin::pin!(second.restore(game_record()));
        assert_waits(waiting.as_mut()).await;
        first.commit().await.expect("commit");
        assert_eq!(waiting.await, Ok(Change::Unchanged));
    }
    second.commit().await.expect("commit");
    assert_eq!(entry_versions(&test).await[0], start + 2);

    archive(&test, game_record()).await;
    let found_again = new_game(source(SOURCE), "game");
    let (mut first, mut second) = (begin(&test).await, begin(&test).await);
    let added = first.create_game(&found_again).await;
    assert_eq!(added, Ok(AddedGame::Restored(game(GAME))));
    {
        let mut waiting = std::pin::pin!(second.create_game(&found_again));
        assert_waits(waiting.as_mut()).await;
        first.commit().await.expect("commit");
        assert_eq!(waiting.await, Err(StoreError::Duplicate));
    }
    assert_eq!(entry_versions(&test).await[0], start + 4);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn archiving_a_source_waits_for_a_game_that_is_being_added() {
    let test = with_relationships().await;
    let (mut import, mut archiving) = (begin(&test).await, begin(&test).await);
    let added = import.create_game(&new_game(source(SOURCE), "new")).await;
    let added = added.expect("add a game").id();
    {
        let mut waiting = std::pin::pin!(archiving.archive(source_record()));
        assert_waits(waiting.as_mut()).await;
        import.commit().await.expect("commit");
        assert_eq!(waiting.await, Ok(Change::Changed));
    }
    archiving.commit().await.expect("commit");
    let details = test.db.game(added, unrestricted(Archived::Included)).await;
    let details = details.expect("read").expect("a game");
    assert!(details.game.source_archived);
    assert_eq!(details.game.entry_version, 1);
}

const ACCESS: &str = "
INSERT INTO devices (id, user_id, public_key, name, platform, arch, client_version)
SELECT gen_random_uuid(), id, sha256(username::bytea), 'Device', 'linux', 'x86_64', '1' FROM users;
INSERT INTO sessions (token_hash, user_id, kind, stage, origin, credential_version, mfa_version,
    revocation_version, idle_expires_at, expires_at, revoked_at)
SELECT sha256((id::text || 'session' || number)::bytea), id, 'browser', 'authenticated',
    'https://example.test', 0, 0, 0, now() + interval '1 hour', now() + interval '1 day',
    CASE number WHEN 2 THEN now() + interval '1 second' END
FROM users, generate_series(1, 2) AS number;
INSERT INTO api_tokens (id, token_hash, display_prefix, kind, user_id, name, expires_at, revoked_at)
SELECT gen_random_uuid(), sha256((id::text || 'token' || number)::bytea), 'aaaaaaaa', 'pat', id,
    'Token', now() + interval '1 day', CASE number WHEN 2 THEN now() + interval '1 second' END
FROM users, generate_series(1, 2) AS number;
";

/// For each account: usable sessions, usable tokens, and those that were
/// revoked before the test.
async fn access(test: &TestDb) -> Vec<String> {
    test.text_column(
        "SELECT concat_ws(' ', username,
            (SELECT count(*) FROM sessions WHERE user_id = users.id AND revoked_at IS NULL),
            (SELECT count(*) FROM api_tokens WHERE user_id = users.id AND revoked_at IS NULL),
            (SELECT count(*) FROM sessions WHERE user_id = users.id
                AND revoked_at = created_at + interval '1 second'),
            (SELECT count(*) FROM api_tokens WHERE user_id = users.id
                AND revoked_at = created_at + interval '1 second'),
            disabled_at IS NULL, revocation_version)
        FROM users ORDER BY username",
    )
    .await
}

pub(super) async fn switch(test: &TestDb, id: &str, enabled: bool) -> Change {
    let id = UserId::parse(id).expect("a user id");
    let mut transaction = test.db.begin_write().await.expect("a transaction");
    let change = if enabled {
        transaction.enable_user(id).await
    } else {
        transaction.disable_user(id).await
    };
    transaction.commit().await.expect("commit");
    change.expect("switch the account")
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_disabled_account_keeps_its_data_and_loses_its_access() {
    let test = with_user_data().await;
    run_model_fixture(&test, ACCESS).await;
    let before = contents(&test, ACCOUNT_STATE).await;
    assert_eq!(access(&test).await, ["Ada 1 1 1 1 t 0", "Bela 1 1 1 1 t 0"]);

    assert_eq!(switch(&test, UNKNOWN, false).await, Change::NotFound);
    assert_eq!(switch(&test, UNKNOWN, true).await, Change::NotFound);
    assert_eq!(switch(&test, ADA, true).await, Change::Unchanged);
    assert_eq!(switch(&test, ADA, false).await, Change::Changed);
    let disabled = contents(&test, &[]).await;
    assert_eq!(access(&test).await, ["Ada 0 0 1 1 f 1", "Bela 1 1 1 1 t 0"]);
    assert_eq!(contents(&test, ACCOUNT_STATE).await, before);
    assert_eq!(switch(&test, ADA, false).await, Change::Unchanged);
    assert_eq!(contents(&test, &[]).await, disabled);

    assert_eq!(switch(&test, ADA, true).await, Change::Changed);
    assert_eq!(
        access(&test).await,
        ["Ada 0 0 1 1 t 1", "Bela 1 1 1 1 t 0"],
        "enabling the account brings no access back"
    );
    assert_eq!(contents(&test, ACCOUNT_STATE).await, before);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn disabling_waits_for_a_token_that_is_being_issued() {
    let test = with_relationships().await;
    let mut issuer = test.db.pool().begin().await.expect("a transaction");
    sqlx::raw_sql(ACCESS)
        .execute(&mut *issuer)
        .await
        .expect("issue access");
    {
        let mut disable = std::pin::pin!(switch(&test, BELA, false));
        assert_waits(disable.as_mut()).await;
        issuer.commit().await.expect("commit");
        assert_eq!(disable.await, Change::Changed);
    }
    assert_eq!(access(&test).await, ["Ada 1 1 1 1 t 0", "Bela 0 0 1 1 f 1"]);
}
