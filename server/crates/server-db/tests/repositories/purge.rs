// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Permanent deletion: it needs a confirmation, removes exactly what the
//! preview showed, and does so entirely or not at all.

use server_db::domain::ports::purge::{
    DependentGame, PurgeImpact, PurgeOutcome, PurgePreview, PurgeStore, PurgeTarget, PurgeToken,
};
use server_db::domain::record_id::UserId;

use super::archive::{ADA, BELA, assert_waits, contents, switch, with_user_data};
use super::*;

const OTHER_SOURCE: &str = "20000000-0000-0000-0000-000000000002";
const OTHER_GAME: &str = "30000000-0000-0000-0000-000000000003";
const OTHER_VERSION: &str = "40000000-0000-0000-0000-000000000004";

fn user(id: &str) -> UserId {
    UserId::parse(id).expect("a user id")
}

async fn with_everything() -> TestDb {
    let test = with_user_data().await;
    run_model_fixture(&test, include_str!("../fixtures/model/purge.sql")).await;
    test
}

/// Archives the target, or disables it if it is an account.
async fn retire(test: &TestDb, target: PurgeTarget) {
    let change = match target {
        PurgeTarget::LibrarySource(id) => archive(test, ArchivableRecord::LibrarySource(id)).await,
        PurgeTarget::Game(id) => archive(test, ArchivableRecord::Game(id)).await,
        PurgeTarget::Version(id) => archive(test, ArchivableRecord::Version(id)).await,
        PurgeTarget::User(id) => switch(test, &id.to_string(), false).await,
    };
    assert_eq!(change, Change::Changed);
}

async fn preview(test: &TestDb, actor: &str, target: PurgeTarget) -> PurgePreview {
    test.db
        .preview_purge(user(actor), target)
        .await
        .expect("a preview")
}

async fn confirm(test: &TestDb, actor: &str, target: PurgeTarget) -> (PurgeImpact, PurgeToken) {
    match preview(test, actor, target).await {
        PurgePreview::Ready { impact, token, .. } => (impact, token),
        other => panic!("no confirmation for {target:?}: {other:?}"),
    }
}

async fn purge(
    test: &TestDb,
    actor: &str,
    target: PurgeTarget,
    token: &PurgeToken,
) -> Result<PurgeOutcome, StoreError> {
    test.db.purge(user(actor), None, target, token).await
}

/// Everything except the confirmations.
async fn data(test: &TestDb) -> BTreeMap<String, Vec<String>> {
    let mut contents = contents(test, &[]).await;
    contents
        .remove("purge_confirmations")
        .expect("the table exists");
    contents
}

/// What articles and stored objects look like once the account is gone.
async fn released(test: &TestDb, account: &str) -> [(&'static str, Vec<String>); 2] {
    let rows = async |sql: String| {
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql))
            .fetch_all(test.db.pool())
            .await
            .expect("read the rows")
    };
    [
        (
            "articles",
            rows(format!(
                "SELECT (to_jsonb(t) || CASE WHEN author_id = '{account}' THEN '{{\"author_id\": null}}'::jsonb
                    ELSE '{{}}' END)::text FROM articles t"
            ))
            .await,
        ),
        (
            "stored_objects",
            rows(format!(
                "SELECT (to_jsonb(t) || CASE WHEN owner_user_id IS DISTINCT FROM '{account}' THEN '{{}}'::jsonb
                    WHEN purpose = 'article_image' THEN '{{\"owner_user_id\": null}}'
                    ELSE '{{\"owner_user_id\": null, \"visibility\": \"owner\"}}' END)::text
                FROM stored_objects t"
            ))
            .await,
        ),
    ]
}

fn targets() -> [PurgeTarget; 4] {
    [
        PurgeTarget::Version(version(VERSION)),
        PurgeTarget::Game(game(GAME)),
        PurgeTarget::LibrarySource(source(SOURCE)),
        PurgeTarget::User(user(ADA)),
    ]
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_steps_cover_every_table_that_refers_to_a_target() {
    // Rows of these tables stay and only lose their reference to the account.
    const KEPT: [&str; 2] = ["articles", "stored_objects"];
    let test = TestDb::migrated().await;
    let references = test
        .text_column(
            "SELECT conrelid::regclass::text || ' ' || confrelid::regclass::text \
             FROM pg_constraint WHERE contype = 'f' ORDER BY 1",
        )
        .await;
    let references: Vec<(&str, &str)> = references
        .iter()
        .map(|reference| reference.split_once(' ').expect("two tables"))
        .collect();
    assert!(references.len() > 60);
    for (target, table) in
        targets()
            .into_iter()
            .zip(["versions", "games", "library_sources", "users"])
    {
        let steps = server_db::Database::purge_tables(target);
        let position = |table: &str| steps.iter().position(|step| *step == table);
        let mut reached = vec![table];
        let mut next = 0;
        while let Some(parent) = reached.get(next).copied() {
            next += 1;
            let own = position(parent).unwrap_or_else(|| panic!("no step for {parent}"));
            if KEPT.contains(&parent) {
                continue;
            }
            for (child, _) in references.iter().filter(|(_, to)| *to == parent) {
                let first = position(child).unwrap_or_else(|| panic!("no step for {child}"));
                assert!(
                    first < own || *child == parent,
                    "{child} has to come before {parent}"
                );
                if !reached.contains(child) {
                    reached.push(child);
                }
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_deletion_removes_exactly_the_target_and_what_belongs_to_it() {
    // The ids of the target and of the records other tables know it by.
    let library = |condition: &str| {
        format!(
            "SELECT id::text FROM library_sources WHERE id = '{SOURCE}' AND {condition}
             UNION SELECT id::text FROM games WHERE library_source_id = '{SOURCE}' AND ({condition} OR id = '{GAME}')
             UNION SELECT s.id::text FROM save_slots s JOIN games g ON g.id = s.game_id
                WHERE g.library_source_id = '{SOURCE}' AND ({condition} OR g.id = '{GAME}')
             UNION SELECT v.id::text FROM versions v JOIN games g ON g.id = v.game_id
                WHERE g.library_source_id = '{SOURCE}' AND ({condition} OR g.id = '{GAME}')"
        )
    };
    let expected = [
        PurgeImpact {
            versions: 1,
            ..PurgeImpact::default()
        },
        PurgeImpact {
            games: 1,
            versions: 2,
            users: 2,
            save_slots: 2,
            save_revisions: 3,
            playtime_seconds: 1860,
            screenshots: 2,
            collections: 3,
            devices: 2,
        },
        PurgeImpact {
            games: 2,
            versions: 3,
            users: 2,
            save_slots: 2,
            save_revisions: 3,
            playtime_seconds: 1860,
            screenshots: 2,
            collections: 3,
            devices: 2,
        },
        PurgeImpact {
            users: 1,
            save_slots: 2,
            save_revisions: 2,
            playtime_seconds: 1807,
            screenshots: 1,
            collections: 3,
            devices: 1,
            ..PurgeImpact::default()
        },
    ];
    let ids = [
        format!("SELECT '{VERSION}'"),
        library("false"),
        library("true"),
        format!(
            "SELECT '{ADA}' UNION SELECT id::text FROM devices WHERE user_id = '{ADA}'
             UNION SELECT id::text FROM collections WHERE user_id = '{ADA}'"
        ),
    ];
    for ((target, expected), ids) in targets().into_iter().zip(expected).zip(ids) {
        let test = with_everything().await;
        retire(&test, target).await;
        let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(ids))
            .fetch_all(test.db.pool())
            .await
            .expect("read the ids");
        let mut kept = data(&test).await;
        if let PurgeTarget::User(_) = target {
            kept.extend(
                released(&test, ADA)
                    .await
                    .map(|(table, rows)| (table.to_owned(), rows)),
            );
        }
        for rows in kept.values_mut() {
            rows.retain(|row| !ids.iter().any(|id| row.contains(id.as_str())));
            rows.sort();
        }

        let (impact, token) = confirm(&test, BELA, target).await;
        assert_eq!(impact, expected, "{target:?}");
        assert_eq!(
            purge(&test, BELA, target, &token).await,
            Ok(PurgeOutcome::Purged)
        );
        let mut after = data(&test).await;
        for (table, rows) in &mut after {
            rows.sort();
            assert_eq!(rows, &kept[table], "{table} after deleting {target:?}");
        }
        assert_eq!(preview(&test, BELA, target).await, PurgePreview::NotFound);
        assert_eq!(
            test.number("SELECT count(*) FROM purge_confirmations")
                .await,
            0
        );
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_the_right_and_fresh_token_deletes_anything() {
    let test = with_everything().await;
    let target = PurgeTarget::Game(game(GAME));
    let other = PurgeTarget::Game(game(OTHER_GAME));
    retire(&test, target).await;
    retire(&test, other).await;
    let before = data(&test).await;

    let (_, replaced) = confirm(&test, ADA, target).await;
    let (_, token) = confirm(&test, ADA, target).await;
    let (_, foreign) = confirm(&test, BELA, target).await;
    let (_, elsewhere) = confirm(&test, ADA, other).await;
    assert_ne!(token, replaced);
    assert_eq!(token.secret().len(), 64);
    let unknown = PurgeToken::new("0".repeat(64));
    for wrong in [&replaced, &foreign, &elsewhere, &unknown] {
        assert_eq!(
            purge(&test, ADA, target, wrong).await,
            Ok(PurgeOutcome::InvalidToken)
        );
    }
    let version = PurgeTarget::Version(version(VERSION));
    for (actor, target) in [(BELA, target), (ADA, other), (ADA, version)] {
        assert_eq!(
            purge(&test, actor, target, &token).await,
            Ok(PurgeOutcome::InvalidToken)
        );
    }
    test.run("UPDATE purge_confirmations SET expires_at = now()")
        .await;
    assert_eq!(
        purge(&test, ADA, target, &token).await,
        Ok(PurgeOutcome::InvalidToken),
        "the token has expired"
    );
    assert_eq!(data(&test).await, before);

    let (_, token) = confirm(&test, ADA, target).await;
    assert_eq!(
        purge(&test, ADA, target, &token).await,
        Ok(PurgeOutcome::Purged)
    );
    assert_eq!(
        purge(&test, ADA, target, &token).await,
        Ok(PurgeOutcome::InvalidToken),
        "a token works once"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn any_change_after_the_preview_calls_for_a_new_one() {
    let account = PurgeTarget::User(user(ADA));
    let by_game = PurgeTarget::Game(game(GAME));
    let by_source = PurgeTarget::LibrarySource(source(SOURCE));
    for (target, change) in [
        (
            by_game,
            format!("UPDATE playtime SET seconds = 1801 WHERE user_id = '{ADA}'"),
        ),
        // The same number of rows, but not the same rows.
        (
            by_game,
            "UPDATE collection_entries SET collection_id = '80000000-0000-0000-0000-000000000002'
                WHERE collection_id = '80000000-0000-0000-0000-000000000001'"
                .to_owned(),
        ),
        (
            by_game,
            format!("DELETE FROM screenshots WHERE user_id = '{BELA}'"),
        ),
        (
            by_game,
            format!("UPDATE games SET archived_at = NULL WHERE id = '{GAME}'"),
        ),
        (
            by_source,
            format!(
                "UPDATE setup_steps SET executable = 'other' WHERE version_id = '{SETUP_VERSION}'"
            ),
        ),
        (
            by_source,
            format!(
                "INSERT INTO version_dependencies (version_id, required_version_id, position)
                VALUES ('{OTHER_VERSION}', '{EMULATOR_VERSION}', 0)"
            ),
        ),
        (
            account,
            format!("DELETE FROM totp_recovery_codes WHERE user_id = '{ADA}'"),
        ),
        (
            account,
            format!("UPDATE users SET disabled_at = NULL WHERE id = '{ADA}'"),
        ),
    ] {
        let test = with_everything().await;
        retire(&test, target).await;
        let (_, token) = confirm(&test, BELA, target).await;
        test.run(&change).await;
        let before = data(&test).await;
        assert_eq!(
            purge(&test, BELA, target, &token).await,
            Ok(PurgeOutcome::Changed),
            "{change}"
        );
        assert_eq!(data(&test).await, before, "{change}");
        // A new preview is enough, unless there is now a reason against it.
        if let PurgePreview::Ready { token, .. } = preview(&test, BELA, target).await {
            assert_eq!(
                purge(&test, BELA, target, &token).await,
                Ok(PurgeOutcome::Purged),
                "{change}"
            );
        } else {
            assert!(change.contains("NULL") || change.contains("version_dependencies"));
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_failure_halfway_keeps_the_data_and_the_token() {
    for (target, last) in
        targets()
            .into_iter()
            .zip(["versions", "games", "library_sources", "users"])
    {
        let test = with_everything().await;
        retire(&test, target).await;
        let (_, token) = confirm(&test, BELA, target).await;
        let before = contents(&test, &[]).await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE FUNCTION fail() RETURNS trigger LANGUAGE plpgsql AS \
                $$ BEGIN RAISE EXCEPTION 'injected'; END $$;
             CREATE TRIGGER fail BEFORE DELETE ON {last} FOR EACH ROW EXECUTE FUNCTION fail();"
        )))
        .execute(test.db.pool())
        .await
        .expect("prepare the failure");
        assert_eq!(
            purge(&test, BELA, target, &token).await,
            Err(StoreError::Failed)
        );
        assert_eq!(contents(&test, &[]).await, before);
        test.run(&format!("DROP TRIGGER fail ON {last}")).await;
        assert_eq!(
            purge(&test, BELA, target, &token).await,
            Ok(PurgeOutcome::Purged),
            "the token was not used up"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn active_records_and_those_in_use_get_no_token() {
    let test = with_everything().await;
    for target in targets() {
        assert_eq!(
            preview(&test, BELA, target).await,
            PurgePreview::NotArchived
        );
    }
    for target in [
        PurgeTarget::Version(version(UNKNOWN)),
        PurgeTarget::Game(game(UNKNOWN)),
        PurgeTarget::LibrarySource(source(UNKNOWN)),
        PurgeTarget::User(user(UNKNOWN)),
    ] {
        assert_eq!(preview(&test, BELA, target).await, PurgePreview::NotFound);
    }
    let dependent = |id: &str, name: &str| DependentGame {
        id: game(id),
        name: name.into(),
    };
    let first = vec![dependent(GAME, "Game")];
    let second = vec![dependent(OTHER_GAME, "Other")];

    // A child of an archived record still has to be archived itself.
    retire(&test, PurgeTarget::Game(game(EMULATOR))).await;
    let release = PurgeTarget::Version(version(EMULATOR_VERSION));
    assert_eq!(
        preview(&test, BELA, release).await,
        PurgePreview::NotArchived
    );
    // The first game starts with the emulator and needs its own setup version.
    retire(&test, release).await;
    let setup = PurgeTarget::Version(version(SETUP_VERSION));
    retire(&test, setup).await;
    for target in [PurgeTarget::Game(game(EMULATOR)), release, setup] {
        assert_eq!(
            preview(&test, BELA, target).await,
            PurgePreview::InUse(first.clone()),
            "{target:?}"
        );
    }
    // Within one library the same references are no obstacle, but another
    // game that takes files from it is.
    let library = PurgeTarget::LibrarySource(source(SOURCE));
    retire(&test, library).await;
    test.run(&format!(
        "UPDATE version_sources SET library_source_id = '{SOURCE}' WHERE version_id = '{OTHER_VERSION}'"
    ))
    .await;
    assert_eq!(
        preview(&test, BELA, library).await,
        PurgePreview::InUse(second)
    );
    assert_eq!(
        test.number("SELECT count(*) FROM purge_confirmations")
            .await,
        0
    );
    test.run(&format!(
        "UPDATE version_sources SET library_source_id = '{OTHER_SOURCE}' WHERE version_id = '{OTHER_VERSION}'"
    ))
    .await;
    let (_, token) = confirm(&test, BELA, library).await;
    assert_eq!(
        purge(&test, BELA, library, &token).await,
        Ok(PurgeOutcome::Purged)
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_deletion_waits_for_writers_and_leaves_them_nothing_to_add_to() {
    let test = with_everything().await;
    let target = PurgeTarget::Game(game(GAME));
    let another = |name: &str| NewVersion {
        game_id: game(GAME),
        name: name.into(),
        sort_key: "3".into(),
        kind: VersionKind::Game,
    };
    retire(&test, target).await;
    let (_, token) = confirm(&test, BELA, target).await;
    let mut writer = begin(&test).await;
    writer
        .create_version(&another("Third"))
        .await
        .expect("add a version");
    {
        let mut waiting = std::pin::pin!(purge(&test, BELA, target, &token));
        assert_waits(waiting.as_mut()).await;
        writer.commit().await.expect("commit");
        assert_eq!(waiting.await, Ok(PurgeOutcome::Changed));
    }

    let (impact, token) = confirm(&test, BELA, target).await;
    assert_eq!(impact.versions, 3);
    assert_eq!(
        purge(&test, BELA, target, &token).await,
        Ok(PurgeOutcome::Purged)
    );
    let mut writer = begin(&test).await;
    assert_eq!(
        writer.create_version(&another("Fourth")).await,
        Err(StoreError::MissingReference)
    );
}
