// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The pool and the baseline migration against a real PostgreSQL server.
//!
//! Every test needs a server and is ignored in a normal test run. Run them with
//!
//! ```text
//! IMPLUVIUM_TEST_DATABASE_URL=postgres://USER:PASSWORD@HOST:5432/postgres \
//!   cargo test -p server-db --test server_db_postgres -- --ignored --test-threads=1
//! ```
//!
//! The user must be allowed to create and drop databases, and the server must
//! require password authentication. Each test creates its own database and
//! drops it at the end, also when the test fails.

mod repositories;

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use server_db::{
    ConnectFailure, Database, DatabaseUrl, DbError, InitialisationState, MIGRATOR, MigrateFailure,
    PoolOptions,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

const URL_VARIABLE: &str = "IMPLUVIUM_TEST_DATABASE_URL";

/// The URL of the maintenance database. A missing variable fails the test:
/// an explicitly requested database test must never pass without a database.
fn admin_url() -> String {
    match std::env::var("IMPLUVIUM_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => panic!(
            "{URL_VARIABLE} is not set: these tests need a PostgreSQL server \
             and must not pass without one"
        ),
    }
}

/// Replaces the database name at the end of a URL.
fn with_database(url: &str, name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let (head, _) = base
        .rsplit_once('/')
        .expect("the URL ends in a database name");
    assert!(
        head.contains("://") && !head.ends_with("//"),
        "the URL ends in a database name"
    );
    match query {
        Some(query) => format!("{head}/{name}?{query}"),
        None => format!("{head}/{name}"),
    }
}

/// Splits `scheme://user:password@host:port/...` into user and host part.
fn user_and_host(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").expect("a URL with a scheme");
    let authority = rest.split(['/', '?']).next().expect("an authority");
    let (userinfo, host) = authority.rsplit_once('@').expect("a URL with credentials");
    let user = userinfo.split(':').next().expect("a user name");
    (format!("{scheme}://{user}"), host.to_owned())
}

fn options() -> PoolOptions {
    PoolOptions {
        max_connections: 2,
        ..PoolOptions::default()
    }
}

/// Drops the test database when it goes out of scope, also during a panic.
struct DropDatabase {
    admin_url: String,
    name: String,
}

impl Drop for DropDatabase {
    fn drop(&mut self) {
        let admin_url = self.admin_url.clone();
        let name = self.name.clone();
        // A destructor cannot await, so a short-lived runtime on its own thread does it.
        let _ = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime to drop the test database");
            // A server that stops answering must not hang the test run.
            let cleanup = async {
                if let Ok(mut connection) = PgConnection::connect(&admin_url).await {
                    let statement = format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)");
                    let _ = sqlx::query(AssertSqlSafe(statement))
                        .execute(&mut connection)
                        .await;
                }
            };
            // The timer needs the runtime context, so the timeout is created inside it.
            let _ = runtime
                .block_on(async { tokio::time::timeout(Duration::from_secs(10), cleanup).await });
        })
        .join();
    }
}

/// A fresh, empty database with a connected pool.
struct TestDb {
    db: Database,
    _drop: DropDatabase,
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

impl TestDb {
    async fn new() -> Self {
        Self::with_pool_options(&options()).await
    }

    async fn with_pool_options(options: &PoolOptions) -> Self {
        let admin_url = admin_url();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_nanos();
        let name = format!(
            "impluvium_test_{}_{nanos:x}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        let mut connection = PgConnection::connect(&admin_url)
            .await
            .expect("the maintenance database accepts the test connection");
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE \"{name}\"")))
            .execute(&mut connection)
            .await
            .expect("the test user may create databases");
        let guard = DropDatabase {
            admin_url: admin_url.clone(),
            name: name.clone(),
        };
        let url = DatabaseUrl::new(with_database(&admin_url, &name));
        let db = Database::connect(&url, options)
            .await
            .expect("the pool connects to the new database");
        Self { db, _drop: guard }
    }

    async fn migrated() -> Self {
        let test = Self::new().await;
        test.db
            .migrate()
            .await
            .expect("the baseline migration applies");
        test
    }

    async fn text_column(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar::<_, String>(sql)
            .fetch_all(self.db.pool())
            .await
            .expect("the catalog query runs")
    }

    async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(self.db.pool())
            .await
            .expect("the count query runs")
    }

    async fn run(&self, sql: &str) {
        // Test statements are written in this file; none carries outside input.
        sqlx::query(AssertSqlSafe(sql.to_owned()))
            .execute(self.db.pool())
            .await
            .unwrap_or_else(|error| panic!("statement failed: {sql}: {error}"));
    }

    /// Runs a statement that must fail and returns its SQLSTATE.
    async fn rejected(&self, sql: &str) -> String {
        match sqlx::query(AssertSqlSafe(sql.to_owned()))
            .execute(self.db.pool())
            .await
        {
            Ok(_) => panic!("statement was accepted: {sql}"),
            Err(sqlx::Error::Database(error)) => error
                .code()
                .map_or_else(String::new, |code| code.into_owned()),
            Err(other) => panic!("unexpected failure of {sql}: {other:?}"),
        }
    }
}

const UNIQUE_VIOLATION: &str = "23505";
const CHECK_VIOLATION: &str = "23514";

const INSERT_SOURCE: &str = "INSERT INTO library_sources (id, name, root_path, updated_at) \
    VALUES (gen_random_uuid(), 'Library', '/library', now())";
const INSERT_GAME: &str = "INSERT INTO games \
    (id, library_source_id, relative_path, name, short_description, description, updated_at) \
    SELECT gen_random_uuid(), id, 'example', 'Example', '', '', now() FROM library_sources";
const INSERT_VERSION: &str = "INSERT INTO versions (id, game_id, name, sort_key, updated_at) \
    SELECT gen_random_uuid(), id, 'First', '1', now() FROM games";
const INSERT_OBJECT: &str = "INSERT INTO stored_objects \
    (id, sha256, size, mime, purpose, visibility) \
    VALUES (gen_random_uuid(), decode(repeat('ab', 32), 'hex'), 1, 'image/png', 'server_logo', 'public')";

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_fresh_database_migrates() {
    let test = TestDb::new().await;
    test.db
        .migrate()
        .await
        .expect("the baseline migration applies");
    let applied = sqlx::query_as::<_, (i64, bool)>(
        "SELECT version, success FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(test.db.pool())
    .await
    .expect("the history is readable");
    assert_eq!(applied, vec![(1, true)]);
    assert_eq!(MIGRATOR.migrations.len(), 1);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_failed_migration_closes_its_session_and_releases_the_lock() {
    let test = TestDb::with_pool_options(&PoolOptions {
        max_connections: 1,
        ..options()
    })
    .await;
    // The test uses a single connection sequentially until the migration fails.
    let old_pid = test.number("SELECT pg_backend_pid()::bigint").await;
    test.run("CREATE TABLE users (collision boolean)").await;
    assert!(matches!(
        test.db.migrate().await,
        Err(DbError::Migrate(MigrateFailure::Execution))
    ));

    assert_ne!(
        test.number("SELECT pg_backend_pid()::bigint").await,
        old_pid
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let session_or_lock: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1) \
                      OR EXISTS (SELECT 1 FROM pg_locks WHERE pid = $1 AND locktype = 'advisory')",
            )
            .bind(i32::try_from(old_pid).expect("a PostgreSQL PID fits int4"))
            .fetch_one(test.db.pool())
            .await
            .expect("the old session and its locks can be checked");
            if !session_or_lock {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the failed migration session and its advisory lock are gone");

    test.run("DROP TABLE users").await;
    test.db.migrate().await.expect("a fresh migration succeeds");
    assert_eq!(
        test.number("SELECT count(*) FROM _sqlx_migrations WHERE success")
            .await,
        1
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn cancelling_a_migration_releases_its_session_lock() {
    let test = TestDb::migrated().await;
    let mut observer = test.db.pool().acquire().await.unwrap();
    let mut barrier = observer.begin().await.unwrap();
    sqlx::query("LOCK TABLE _sqlx_migrations IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *barrier)
        .await
        .unwrap();

    // The table lock holds the migrator in place after it takes its advisory lock.
    let wait_for_lock = async {
        loop {
            let locked: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted \
                 AND pg_backend_pid() = ANY (pg_blocking_pids(pid)))",
            )
            .fetch_one(&mut *barrier)
            .await
            .unwrap();
            if locked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    // The select drops the pending migration future before the table lock is released.
    tokio::select! {
        biased;
        observed = tokio::time::timeout(Duration::from_secs(5), wait_for_lock) => {
            observed.expect("the migration must hold the advisory lock before cancellation");
        }
        result = test.db.migrate() => panic!("the migration finished before cancellation: {result:?}"),
    }
    barrier.commit().await.unwrap();

    tokio::time::timeout(Duration::from_secs(5), MIGRATOR.run(&mut *observer))
        .await
        .expect("an independent session must be able to acquire the advisory lock")
        .expect("the next migration succeeds");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn migrating_twice_changes_nothing() {
    let test = TestDb::migrated().await;
    test.run("INSERT INTO instance_identity (layout_version) VALUES (1)")
        .await;
    test.db.migrate().await.expect("the second run is accepted");
    assert_eq!(
        test.number("SELECT count(*) FROM _sqlx_migrations").await,
        1
    );
    assert_eq!(
        test.number("SELECT count(*) FROM instance_identity").await,
        1
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_schema_has_exactly_the_expected_tables() {
    let test = TestDb::migrated().await;
    let tables = test
        .text_column(
            "SELECT table_name::text FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_type = 'BASE TABLE' ORDER BY 1",
        )
        .await;
    assert_eq!(
        tables,
        [
            "_sqlx_migrations",
            "api_tokens",
            "article_tag_links",
            "articles",
            "auth_throttles",
            "banned_age_ratings",
            "collection_entries",
            "collections",
            "companies",
            "content_key_binding",
            "device_access_tokens",
            "device_challenges",
            "devices",
            "external_identities",
            "game_age_ratings",
            "game_companies",
            "game_images",
            "game_ratings",
            "game_tag_links",
            "game_tags",
            "games",
            "instance_identity",
            "instance_initialisation",
            "invitations",
            "launch_keys",
            "launch_options",
            "library_sources",
            "library_tombstones",
            "news_tags",
            "oidc_auth_flows",
            "pairing_requests",
            "passkey_credentials",
            "password_credentials",
            "playtime",
            "save_slot_revisions",
            "save_slots",
            "screenshots",
            "server_settings",
            "sessions",
            "setup_steps",
            "stored_objects",
            "ticket_key_generation",
            "totp_credentials",
            "totp_recovery_codes",
            "user_group_memberships",
            "user_groups",
            "users",
            "version_dependencies",
            "version_source_files",
            "version_sources",
            "versions",
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_product_schema_matches_its_snapshot() {
    let test = TestDb::migrated().await;
    let actual = test
        .text_column(include_str!("fixtures/schema/product-catalog.sql"))
        .await
        .join("\n");
    let expected = include_str!("fixtures/schema/product-catalog.txt").trim_end();
    assert!(
        expected == actual,
        "product schema differs from the checked-in snapshot. Complete actual snapshot:\n{actual}"
    );
    test.run("ALTER TABLE games ALTER COLUMN name TYPE text COLLATE \"C\"")
        .await;
    test.run("ALTER TABLE server_settings DISABLE TRIGGER server_settings_keep_singleton")
        .await;
    let changed = test
        .text_column(include_str!("fixtures/schema/product-catalog.sql"))
        .await;
    assert!(changed.iter().any(|entry| {
        entry.starts_with("column games.name ") && entry.ends_with("collation=pg_catalog.\"C\"")
    }));
    assert!(changed.iter().any(|entry| {
        entry.starts_with("trigger CREATE TRIGGER server_settings_keep_singleton ")
            && entry.ends_with("enabled=D")
    }));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn settings_are_seeded_and_only_one_row_is_permitted() {
    let test = TestDb::migrated().await;
    assert_eq!(test.number("SELECT count(*) FROM server_settings").await, 1);
    assert_eq!(
        test.number(
            "SELECT count(*) FROM server_settings WHERE singleton AND logo_object_id IS NULL \
             AND server_name = 'impluvium' AND metadata_providers = '{}' \
             AND save_slot_count_limit = 5 AND save_slot_size_limit = 10485760 \
             AND save_slot_history_limit = 3 AND show_game_panel_text_decoration"
        )
        .await,
        1
    );
    assert_eq!(
        test.rejected("INSERT INTO server_settings (updated_at) VALUES (now())")
            .await,
        UNIQUE_VIOLATION
    );
    assert_eq!(
        test.rejected("INSERT INTO server_settings (singleton, updated_at) VALUES (false, now())")
            .await,
        CHECK_VIOLATION
    );
    for sql in ["DELETE FROM server_settings", "TRUNCATE server_settings"] {
        assert_eq!(test.rejected(sql).await, CHECK_VIOLATION, "{sql}");
    }
    test.run("UPDATE server_settings SET server_name = 'Example Library'")
        .await;
    assert_eq!(
        test.number("SELECT count(*) FROM server_settings WHERE server_name = 'Example Library'")
            .await,
        1
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn library_keys_include_archived_rows_and_sort_keys_can_repeat() {
    let test = TestDb::migrated().await;
    test.run(INSERT_SOURCE).await;
    test.run(INSERT_GAME).await;
    test.run(INSERT_VERSION).await;
    test.run("UPDATE games SET archived_at = now()").await;
    test.run("UPDATE versions SET archived_at = now()").await;
    assert_eq!(test.rejected(INSERT_GAME).await, UNIQUE_VIOLATION);
    assert_eq!(test.rejected(INSERT_VERSION).await, UNIQUE_VIOLATION);
    test.run(
        "INSERT INTO versions (id, game_id, name, sort_key, updated_at) \
         SELECT gen_random_uuid(), id, 'Second', '1', now() FROM games",
    )
    .await;
    test.run(INSERT_SOURCE).await;
    test.run(
        "INSERT INTO games \
         (id, library_source_id, relative_path, name, short_description, description, updated_at) \
         SELECT gen_random_uuid(), id, 'example', 'Example', '', '', now() FROM library_sources \
         WHERE id NOT IN (SELECT library_source_id FROM games)",
    )
    .await;
    for sql in [
        "UPDATE games SET relative_path = '../outside'",
        "UPDATE games SET relative_path = '/outside'",
        "UPDATE library_sources SET root_path = 'library'",
        "UPDATE library_sources SET root_path = '/library/../outside'",
        "UPDATE library_sources SET root_path = '//'",
        "UPDATE library_sources SET root_path = '/library//games'",
        "UPDATE library_sources SET root_path = '/library/'",
    ] {
        assert_eq!(test.rejected(sql).await, CHECK_VIOLATION, "{sql}");
    }
    test.run("UPDATE library_sources SET root_path = '/'").await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn stored_object_generation_and_size_are_positive_and_bounded() {
    let test = TestDb::migrated().await;
    test.run(INSERT_OBJECT).await;
    assert_eq!(
        test.number("SELECT generation::bigint FROM stored_objects")
            .await,
        1
    );
    test.run("UPDATE stored_objects SET generation = 18446744073709551615")
        .await;
    assert_eq!(
        test.number(
            "SELECT count(*) FROM stored_objects \
             WHERE generation = 18446744073709551615 AND size = 1"
        )
        .await,
        1
    );
    test.run("UPDATE stored_objects SET size = 18446744073709551615")
        .await;
    assert_eq!(
        test.number("SELECT count(*) FROM stored_objects WHERE size = 18446744073709551615")
            .await,
        1
    );
    for sql in [
        "UPDATE stored_objects SET generation = 0",
        "UPDATE stored_objects SET generation = 1.1",
        "UPDATE stored_objects SET generation = 18446744073709551616",
        "UPDATE stored_objects SET size = 0",
        "UPDATE stored_objects SET size = 1.1",
        "UPDATE stored_objects SET size = 18446744073709551616",
        "UPDATE stored_objects SET size = 'NaN'",
        "UPDATE server_settings SET save_slot_size_limit = -0.1",
    ] {
        assert_eq!(test.rejected(sql).await, CHECK_VIOLATION, "{sql}");
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn owner_visible_objects_require_an_owner() {
    let test = TestDb::migrated().await;
    test.run(INSERT_OBJECT).await;
    assert_eq!(
        test.rejected("UPDATE stored_objects SET visibility = 'owner'")
            .await,
        CHECK_VIOLATION
    );
    test.run(
        "INSERT INTO users (id, username, username_normalized, email, display_name, updated_at) \
         VALUES (gen_random_uuid(), 'example', 'example', 'user@example.test', 'Example', now())",
    )
    .await;
    test.run(
        "UPDATE stored_objects SET visibility = 'owner', owner_user_id = (SELECT id FROM users)",
    )
    .await;
    assert_eq!(
        test.rejected("UPDATE stored_objects SET owner_user_id = NULL")
            .await,
        CHECK_VIOLATION
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_version_needs_complete_manifest_metadata_to_be_ready() {
    let test = TestDb::migrated().await;
    test.run(INSERT_SOURCE).await;
    test.run(INSERT_GAME).await;
    test.run(INSERT_VERSION).await;
    test.run(
        "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility) \
         VALUES (gen_random_uuid(), decode(repeat('ab', 32), 'hex'), 1, \
         'application/vnd.impluvium.manifest.v3+protobuf', 'manifest', 'users')",
    )
    .await;
    assert_eq!(
        test.number(
            "SELECT count(*) FROM versions WHERE status = 'pending' AND manifest_id IS NULL"
        )
        .await,
        1
    );
    for sql in [
        "UPDATE versions SET status = 'ready'",
        "UPDATE versions SET status = 'unknown'",
        "UPDATE versions SET manifest_id = decode(repeat('ab', 32), 'hex')",
    ] {
        assert_eq!(test.rejected(sql).await, CHECK_VIOLATION, "{sql}");
    }
    test.run(
        "UPDATE versions SET status = 'ready', manifest_object_id = (SELECT id FROM stored_objects), \
         manifest_id = decode(repeat('ab', 32), 'hex'), manifest_format = 3, \
         descriptor_revision = 18446744073709551615, manifest_size = 1, \
         file_count = 1, total_size = 18446744073709551615, chunk_count = 1",
    )
    .await;
    test.run("UPDATE versions SET manifest_size = 536870912")
        .await;
    for sql in [
        "UPDATE versions SET manifest_format = 2",
        "UPDATE versions SET descriptor_revision = 0",
        "UPDATE versions SET descriptor_revision = 18446744073709551616",
        "UPDATE versions SET manifest_size = 0",
        "UPDATE versions SET manifest_size = 536870913",
        "UPDATE versions SET total_size = 18446744073709551616",
    ] {
        assert_eq!(test.rejected(sql).await, CHECK_VIOLATION, "{sql}");
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn object_foreign_keys_restrict_deletion() {
    let test = TestDb::migrated().await;
    test.run(INSERT_OBJECT).await;
    test.run("UPDATE server_settings SET logo_object_id = (SELECT id FROM stored_objects)")
        .await;
    // PostgreSQL 16 and 17 report foreign_key_violation. PostgreSQL 18 reports restrict_violation.
    let code = test.rejected("DELETE FROM stored_objects").await;
    assert!(
        matches!(code.as_str(), "23503" | "23001"),
        "unexpected SQLSTATE: {code}"
    );
    assert_eq!(
        test.number(
            "SELECT count(*) FROM pg_constraint WHERE contype = 'f' \
             AND confrelid = 'public.stored_objects'::regclass AND confdeltype <> 'r'"
        )
        .await,
        0
    );
    test.run("UPDATE server_settings SET logo_object_id = NULL")
        .await;
    test.run("DELETE FROM stored_objects").await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn every_foreign_key_has_a_matching_index_prefix() {
    let test = TestDb::migrated().await;
    let missing = test
        .text_column(
            "SELECT k.conname::text FROM pg_constraint k \
             WHERE k.connamespace = 'public'::regnamespace AND k.contype = 'f' \
               AND NOT EXISTS (SELECT 1 FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                 JOIN pg_am a ON a.oid = c.relam \
                 WHERE i.indrelid = k.conrelid AND i.indisvalid AND i.indisready \
                   AND a.amname = 'btree' AND i.indpred IS NULL \
                   AND i.indnkeyatts >= cardinality(k.conkey) \
                   AND ARRAY(SELECT col FROM unnest(i.indkey) WITH ORDINALITY AS key(col, position) \
                             WHERE position <= cardinality(k.conkey) ORDER BY position) = k.conkey)",
        )
        .await;
    assert!(missing.is_empty(), "unindexed foreign keys: {missing:?}");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn single_row_tables_reject_a_second_row() {
    let test = TestDb::migrated().await;
    test.run("INSERT INTO instance_identity (layout_version) VALUES (1)")
        .await;
    assert_eq!(
        test.rejected("INSERT INTO instance_identity (layout_version) VALUES (1)")
            .await,
        UNIQUE_VIOLATION
    );
    assert_eq!(
        test.rejected(
            "INSERT INTO instance_identity (singleton, layout_version) VALUES (false, 1)"
        )
        .await,
        CHECK_VIOLATION
    );
    assert_eq!(
        test.rejected("UPDATE instance_identity SET layout_version = 0")
            .await,
        CHECK_VIOLATION
    );
    test.run("INSERT INTO instance_initialisation (state) VALUES ('started')")
        .await;
    assert_eq!(
        test.rejected("INSERT INTO instance_initialisation (state) VALUES ('started')")
            .await,
        UNIQUE_VIOLATION
    );
    assert_eq!(
        test.rejected(
            "INSERT INTO instance_initialisation (singleton, state) VALUES (false, 'started')"
        )
        .await,
        CHECK_VIOLATION
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_one_content_key_binding_is_active() {
    let test = TestDb::migrated().await;
    test.run(
        "INSERT INTO content_key_binding (key_id, public_key, algorithm) \
         VALUES (decode('0001020304050607', 'hex'), decode(repeat('ab', 32), 'hex'), 'ed25519')",
    )
    .await;
    assert_eq!(
        test.rejected(
            "INSERT INTO content_key_binding (key_id, public_key, algorithm) \
             VALUES (decode('0807060504030201', 'hex'), decode(repeat('cd', 32), 'hex'), 'ed25519')"
        )
        .await,
        UNIQUE_VIOLATION
    );
    // Retiring the binding frees the slot.
    test.run("UPDATE content_key_binding SET retired_at = now()")
        .await;
    test.run(
        "INSERT INTO content_key_binding (key_id, public_key, algorithm) \
         VALUES (decode('0807060504030201', 'hex'), decode(repeat('cd', 32), 'hex'), 'ed25519')",
    )
    .await;
    assert_eq!(
        test.number("SELECT count(*) FROM content_key_binding")
            .await,
        2
    );
    assert_eq!(
        test.number("SELECT count(*) FROM content_key_binding WHERE retired_at IS NULL")
            .await,
        1
    );
    // The key may be bound once, whatever its state.
    assert_eq!(
        test.rejected(
            "INSERT INTO content_key_binding (key_id, public_key, algorithm, retired_at) \
             VALUES (decode('0807060504030201', 'hex'), decode(repeat('cd', 32), 'hex'), 'ed25519', now())"
        )
        .await,
        UNIQUE_VIOLATION
    );
    for statement in [
        // wrong key id length
        "INSERT INTO content_key_binding (key_id, public_key, algorithm, retired_at) \
         VALUES (decode('00', 'hex'), decode(repeat('ee', 32), 'hex'), 'ed25519', now())",
        // wrong public key length
        "INSERT INTO content_key_binding (key_id, public_key, algorithm, retired_at) \
         VALUES (decode('0001020304050607', 'hex'), decode(repeat('ee', 31), 'hex'), 'ed25519', now())",
        // unknown algorithm
        "INSERT INTO content_key_binding (key_id, public_key, algorithm, retired_at) \
         VALUES (decode('0001020304050607', 'hex'), decode(repeat('ee', 32), 'hex'), 'rsa', now())",
        // retired before it was created
        "INSERT INTO content_key_binding (key_id, public_key, algorithm, created_at, retired_at) \
         VALUES (decode('0001020304050607', 'hex'), decode(repeat('ee', 32), 'hex'), 'ed25519', now(), now() - interval '1 day')",
    ] {
        assert_eq!(
            test.rejected(statement).await,
            CHECK_VIOLATION,
            "{statement}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_initialisation_state_matches_its_completion_time() {
    let test = TestDb::migrated().await;
    for statement in [
        "INSERT INTO instance_initialisation (state) VALUES ('finished')",
        "INSERT INTO instance_initialisation (state, completed_at) VALUES ('started', now())",
        "INSERT INTO instance_initialisation (state) VALUES ('completed')",
        "INSERT INTO instance_initialisation (state, started_at, completed_at) \
         VALUES ('completed', now(), now() - interval '1 day')",
    ] {
        assert_eq!(
            test.rejected(statement).await,
            CHECK_VIOLATION,
            "{statement}"
        );
    }
    test.run("INSERT INTO instance_initialisation (state) VALUES ('started')")
        .await;
    test.run("UPDATE instance_initialisation SET state = 'completed', completed_at = now()")
        .await;
    assert_eq!(
        test.number("SELECT count(*) FROM instance_initialisation WHERE state = 'completed'")
            .await,
        1
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn ticket_key_generations_are_checked() {
    let test = TestDb::migrated().await;
    let insert = |generation: &str, key_id: &str, switch: &str| {
        format!(
            "INSERT INTO ticket_key_generation (generation, key_id, switch_at) \
             VALUES ({generation}, decode('{key_id}', 'hex'), {switch})"
        )
    };
    let at = |year: u32| format!("'{year}-01-01T00:00:00Z'");
    test.run(&insert("1", "0001020304050607", &at(2030))).await;
    test.run(&insert("4294967295", "0807060504030201", &at(2031)))
        .await;
    for statement in [
        insert("0", "0001020304050607", &at(2032)),
        insert("4294967296", "0001020304050607", &at(2032)),
        insert("2", "00", &at(2032)),
    ] {
        assert_eq!(
            test.rejected(&statement).await,
            CHECK_VIOLATION,
            "{statement}"
        );
    }
    assert_eq!(
        test.rejected(&insert("2", "0001020304050607", &at(2031)))
            .await,
        UNIQUE_VIOLATION,
        "a switch time is used once"
    );
    assert_eq!(
        test.rejected(&insert("1", "0001020304050607", &at(2033)))
            .await,
        UNIQUE_VIOLATION,
        "a generation is used once"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_edited_applied_migration_is_refused() {
    let test = TestDb::migrated().await;
    // The recorded checksum no longer matches the embedded file, as if the file
    // had been edited after it was applied.
    test.run(
        "UPDATE _sqlx_migrations SET checksum = decode(repeat('00', 48), 'hex') \
         WHERE version = 1",
    )
    .await;
    let error = test
        .db
        .migrate()
        .await
        .expect_err("the changed migration is refused");
    assert!(
        matches!(error, DbError::Migrate(MigrateFailure::ChecksumMismatch)),
        "{error:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_applied_migration_unknown_to_this_build_is_refused() {
    let test = TestDb::migrated().await;
    test.run(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES (999, 'from a newer version', true, decode(repeat('00', 48), 'hex'), 0)",
    )
    .await;
    let error = test
        .db
        .migrate()
        .await
        .expect_err("the unknown migration is refused");
    assert!(
        matches!(error, DbError::Migrate(MigrateFailure::UnknownApplied)),
        "{error:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_wrong_password_is_reported_without_leaking_it() {
    const WRONG: &str = "wrong-pw-marker-c0ffee";
    let admin = admin_url();
    let (user_part, host_part) = user_and_host(&admin);
    let database = admin.rsplit_once('/').expect("a database name").1;
    let url = DatabaseUrl::new(format!("{user_part}:{WRONG}@{host_part}/{database}"));
    let error = Database::connect(&url, &options())
        .await
        .expect_err("the server must require password authentication and refuse the wrong one");
    assert!(
        matches!(error, DbError::Connect(ConnectFailure::Authentication)),
        "{error:?}"
    );
    let host = host_part
        .rsplit_once(':')
        .map_or(host_part.as_str(), |(host, _)| host);
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains(WRONG), "the password leaked: {text}");
        assert!(!text.contains(host), "the host leaked: {text}");
    }
    assert!(!format!("{url:?} {url}").contains(WRONG));
}

fn now_micros() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_micros(),
    )
    .expect("a time that fits")
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_instance_identity_is_read() {
    let test = TestDb::migrated().await;
    assert_eq!(test.db.instance_identity().await.unwrap(), None);
    test.run("INSERT INTO instance_identity (layout_version) VALUES (7)")
        .await;
    let identity = test.db.instance_identity().await.unwrap().expect("a row");
    assert_eq!(identity.layout_version, 7);
    assert_eq!(identity.instance_id.len(), 36, "{}", identity.instance_id);
    // The server clock and the test clock agree to within a minute.
    assert!((identity.created_at_micros - now_micros()).abs() < 60_000_000);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_the_active_content_key_binding_is_read() {
    let test = TestDb::migrated().await;
    assert_eq!(test.db.active_content_key_binding().await.unwrap(), None);
    test.run(
        "INSERT INTO content_key_binding (key_id, public_key, algorithm) \
         VALUES (decode('0001020304050607', 'hex'), decode(repeat('ab', 32), 'hex'), 'ed25519')",
    )
    .await;
    let binding = test
        .db
        .active_content_key_binding()
        .await
        .unwrap()
        .expect("an active binding");
    assert_eq!(binding.key_id, [0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(binding.public_key, [0xab; 32]);
    assert_eq!(binding.algorithm, "ed25519");
    test.run("UPDATE content_key_binding SET retired_at = now()")
        .await;
    assert_eq!(test.db.active_content_key_binding().await.unwrap(), None);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn ticket_key_generations_are_listed_lowest_first() {
    let test = TestDb::migrated().await;
    assert!(test.db.ticket_key_generations().await.unwrap().is_empty());
    test.run(
        "INSERT INTO ticket_key_generation (generation, key_id, switch_at) VALUES \
         (2, decode('0807060504030201', 'hex'), '2031-01-01T00:00:00Z'), \
         (1, decode('0001020304050607', 'hex'), '2030-01-01T00:00:00Z')",
    )
    .await;
    let generations = test.db.ticket_key_generations().await.unwrap();
    let numbers: Vec<i64> = generations.iter().map(|g| g.generation).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(generations[0].key_id, [0, 1, 2, 3, 4, 5, 6, 7]);
    // 2030-01-01T00:00:00Z
    assert_eq!(generations[0].switch_at_micros, 1_893_456_000_000_000);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_initialisation_state_is_read() {
    let test = TestDb::migrated().await;
    assert_eq!(test.db.initialisation().await.unwrap(), None);
    test.run("INSERT INTO instance_initialisation (state) VALUES ('started')")
        .await;
    let started = test.db.initialisation().await.unwrap().expect("a row");
    assert_eq!(started.state, InitialisationState::Started);
    assert_eq!(started.completed_at_micros, None);
    test.run("UPDATE instance_initialisation SET state = 'completed', completed_at = now()")
        .await;
    let completed = test.db.initialisation().await.unwrap().expect("a row");
    assert_eq!(completed.state, InitialisationState::Completed);
    assert!(completed.completed_at_micros.unwrap() >= completed.started_at_micros);
}

const RELATIONSHIPS: &str = include_str!("fixtures/model/relationships.sql");

async fn run_model_fixture(test: &TestDb, fixture: &'static str) {
    sqlx::raw_sql(fixture)
        .execute(test.db.pool())
        .await
        .expect("the model fixture and its assertions succeed");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn original_relationships_and_list_positions_are_representable() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    let images = test
        .text_column(
            "SELECT role || ':' || position || ':' || right(object_id::text, 1) \
             FROM game_images ORDER BY role, position",
        )
        .await;
    assert_eq!(
        images,
        [
            "carousel:0:1",
            "carousel:1:2",
            "carousel:2:1",
            "library:0:2"
        ]
    );
    let saves = test
        .text_column(
            "SELECT slot_index || ':' || seq || ':' || right(object_id::text, 1) \
             FROM save_slot_revisions JOIN save_slots ON save_slots.id = slot_id ORDER BY seq",
        )
        .await;
    assert_eq!(saves, ["0:0:3", "0:1:4"]);
    assert_eq!(
        test.text_column(
            "SELECT legacy_client_id FROM save_slots \
             WHERE legacy_client_id IS NOT NULL AND last_used_device_id IS NULL"
        )
        .await,
        ["legacy-device"]
    );
    assert_eq!(
        test.text_column("SELECT seconds || ':' || (updated_at > created_at)::text FROM playtime")
            .await,
        ["1800:true"]
    );
    assert_eq!(
        test.text_column(
            "SELECT platform || ':' || launch_key || ':' || coalesce(emulator_launch_key, '') \
             FROM launch_options WHERE launch_key = 'Play' ORDER BY position",
        )
        .await,
        ["1:Play:Run", "2:Play:"]
    );
    assert_eq!(
        test.text_column(
            "SELECT unnest(legacy_emulator_suggestions) FROM launch_options \
             WHERE launch_key = 'Run' AND emulator_game_id IS NULL"
        )
        .await,
        ["zip", "rom", "zip"]
    );
    assert_eq!(
        test.text_column(
            "SELECT manifest_path || ':' || source_path || ':' || (library_source_id IS NULL)::text \
             FROM version_source_files JOIN version_sources USING (version_id) \
             WHERE position = source_position ORDER BY position",
        )
        .await,
        ["play.exe:original.exe:false", "play:play:true"]
    );
    assert_eq!(
        test.text_column("SELECT role FROM game_companies ORDER BY role")
            .await,
        ["developer", "publisher"]
    );
    assert_eq!(
        test.text_column(
            "SELECT organization || ':' || rating FROM banned_age_ratings ORDER BY rating"
        )
        .await,
        ["PEGI:16", "PEGI:18"]
    );
    assert_eq!(
        test.number("SELECT count(*) FROM collections WHERE kind IS NULL")
            .await,
        2
    );
    assert_eq!(
        test.number("SELECT count(*) FROM collections WHERE kind = 'library'")
            .await,
        2
    );
    assert_eq!(
        test.number(
            "SELECT count(*) FROM users u WHERE NOT EXISTS \
             (SELECT 1 FROM password_credentials p WHERE p.user_id = u.id)"
        )
        .await,
        2
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn relationships_reject_wrong_parents_positions_and_keys() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    run_model_fixture(
        &test,
        include_str!("fixtures/model/relationship-rejections.sql"),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn direct_deletion_of_referenced_game_data_is_refused() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    // The descriptor relation protects its concrete target even when it
    // carries no imported version identifier.
    test.run(
        "UPDATE launch_options SET emulator_version_id = NULL WHERE emulator_launch_key = 'Run'",
    )
    .await;
    for sql in [
        "DELETE FROM stored_objects WHERE purpose = 'save_revision'",
        "DELETE FROM stored_objects WHERE purpose = 'screenshot'",
        "DELETE FROM games WHERE kind = 'game'",
        "DELETE FROM launch_keys WHERE launch_key = 'Run'",
        "DELETE FROM launch_options WHERE launch_key = 'Run'",
        "DELETE FROM versions WHERE kind = 'setup_only'",
        "DELETE FROM version_sources WHERE position = 1",
    ] {
        let code = test.rejected(sql).await;
        assert!(matches!(code.as_str(), "23503" | "23001"), "{sql}: {code}");
    }
    assert_eq!(
        test.number(
            "SELECT count(*) FROM pg_constraint WHERE contype = 'f' \
             AND connamespace = 'public'::regnamespace AND confdeltype <> 'r'"
        )
        .await,
        0
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn full_descriptor_reorders_retained_keys_without_breaking_emulator_references() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    run_model_fixture(&test, include_str!("fixtures/model/descriptor-reorder.sql")).await;
    for sql in [
        "SELECT count(*) FROM launch_options JOIN versions ON version_id = versions.id \
         WHERE versions.name = 'Emulator'",
        "SELECT count(*) FROM setup_steps JOIN versions ON version_id = versions.id \
         WHERE versions.name = 'Emulator'",
    ] {
        assert_eq!(test.number(sql).await, 128);
    }

    let swaps = [
        (
            "UPDATE launch_options SET position = $1 WHERE launch_key = $2 \
             AND version_id = (SELECT id FROM versions WHERE name = 'Emulator')",
            "launch_options_uq_position",
            ["Run", "Extra 1"],
        ),
        (
            "UPDATE setup_steps SET position = $1 WHERE step_id = $2 \
             AND version_id = (SELECT id FROM versions WHERE name = 'Emulator')",
            "setup_steps_uq_position",
            ["Step 0", "Step 1"],
        ),
    ];
    for &(sql, constraint, [first, _]) in &swaps {
        let mut transaction = test.db.pool().begin().await.expect("begin immediate swap");
        let error = sqlx::query(sql)
            .bind(1)
            .bind(first)
            .execute(&mut *transaction)
            .await
            .expect_err("the first update conflicts with the occupied position");
        let error = error.as_database_error().expect("a PostgreSQL error");
        assert_eq!(error.code().as_deref(), Some(UNIQUE_VIOLATION));
        assert_eq!(error.constraint(), Some(constraint));
        transaction
            .rollback()
            .await
            .expect("discard the failed edit");
    }

    let mut transaction = test.db.pool().begin().await.expect("begin descriptor edit");
    sqlx::query("SET CONSTRAINTS launch_options_uq_position, setup_steps_uq_position DEFERRED")
        .execute(&mut *transaction)
        .await
        .expect("defer position uniqueness for this edit");
    for (sql, _, [first, second]) in swaps {
        for (position, key) in [(1, first), (0, second)] {
            let result = sqlx::query(sql)
                .bind(position)
                .bind(key)
                .execute(&mut *transaction)
                .await
                .expect("move a retained key into its new position");
            assert_eq!(result.rows_affected(), 1);
        }
    }
    sqlx::query(
        "UPDATE versions SET descriptor_revision = descriptor_revision + 1, updated_at = now() \
         WHERE name = 'Emulator'",
    )
    .execute(&mut *transaction)
    .await
    .expect("advance the descriptor revision with the reordering");
    transaction
        .commit()
        .await
        .expect("commit the reordered descriptor");

    assert_eq!(
        test.text_column(
            "SELECT caller.launch_key || ':' || target.launch_key || ':' || target.position \
             FROM launch_options caller JOIN launch_options target \
             ON (caller.emulator_target_version_id, caller.emulator_game_id, caller.platform, caller.emulator_launch_key) \
                 = (target.version_id, target.game_id, target.platform, target.launch_key) \
             ORDER BY caller.launch_key"
        )
        .await,
        ["Play:Run:1", "Play alternate:Extra 1:0"]
    );
    assert_eq!(
        test.text_column(
            "SELECT step_id FROM setup_steps JOIN versions ON version_id = versions.id \
             WHERE versions.name = 'Emulator' AND position IN (0, 1) ORDER BY position"
        )
        .await,
        ["Step 1", "Step 0"]
    );
    assert_eq!(
        test.number("SELECT descriptor_revision::bigint FROM versions WHERE name = 'Emulator'")
            .await,
        2
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn unverified_import_material_cannot_bind_to_product_rows() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    run_model_fixture(&test, include_str!("fixtures/model/import-conflicts.sql")).await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn long_manifest_paths_and_wide_timestamps_round_trip() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    let path: String = sqlx::query_scalar(
        "SELECT string_agg(component, '/' ORDER BY part) FROM (\
             SELECT part, left(string_agg(encode(sha256((part::text || ':' || segment::text)::bytea), 'hex'), \
                 '' ORDER BY segment), 255) AS component \
             FROM generate_series(1, 16) AS part CROSS JOIN generate_series(1, 4) AS segment \
             GROUP BY part\
         ) AS path_parts",
    )
    .fetch_one(test.db.pool())
    .await
    .expect("generate a poorly compressible portable path");
    assert_eq!(path.len(), 4095);

    let insert = "INSERT INTO version_source_files \
        (version_id, manifest_path, source_position, source_path, size, mtime_ns, manifest_path_hash) \
        VALUES ('40000000-0000-0000-0000-000000000001', $1, $2, 'file', 18446744073709551615, \
            170141183460469231731687303715884105727, sha256(convert_to($1, 'UTF8'))) \
        RETURNING manifest_path, size::text, mtime_ns::text";
    let saved: (String, String, String) = sqlx::query_as(insert)
        .bind(&path)
        .bind(0)
        .fetch_one(test.db.pool())
        .await
        .expect("the exact path and wide integers fit");
    assert_eq!(saved.0, path);
    assert_eq!(saved.1, u64::MAX.to_string());
    assert_eq!(saved.2, i128::MAX.to_string());
    assert_eq!(
        test.text_column(
            "SELECT mtime_ns::text FROM version_source_files WHERE manifest_path = 'play'"
        )
        .await,
        ["-987654321"]
    );
    let error = sqlx::query_as::<_, (String, String, String)>(insert)
        .bind(&path)
        .bind(1)
        .fetch_one(test.db.pool())
        .await
        .expect_err("the same long path cannot point to another layer");
    let error = error.as_database_error().expect("a PostgreSQL error");
    assert_eq!(error.code().as_deref(), Some(UNIQUE_VIOLATION));
    assert_eq!(error.constraint(), Some("version_source_files_pk"));
    assert_eq!(
        test.rejected("UPDATE version_source_files SET mtime_ns = -0.1")
            .await,
        CHECK_VIOLATION
    );
    assert_eq!(
        test.rejected(
            "UPDATE version_source_files SET manifest_path_hash = sha256('wrong'::bytea)"
        )
        .await,
        CHECK_VIOLATION
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn imported_password_algorithms_and_identity_text_follow_the_contract() {
    const ARGON2I: &str = "$argon2i$v=19$m=65536,t=3,p=4$c3ludGhldGljLXNhbHQ$YWJjZA";
    const ARGON2D: &str = "$argon2d$v=19$m=65536,t=3,p=4$c3ludGhldGljLXNhbHQ$ZWZnaA";
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    sqlx::query(
        "INSERT INTO password_credentials (user_id, hash_algorithm, password_hash) \
         VALUES ('10000000-0000-0000-0000-000000000001', 'argon2i', $1), \
                ('10000000-0000-0000-0000-000000000002', 'argon2d', $2)",
    )
    .bind(ARGON2I)
    .bind(ARGON2D)
    .execute(test.db.pool())
    .await
    .expect("the imported PHC strings are representable");
    assert_eq!(
        test.text_column(
            "SELECT hash_algorithm || ':' || password_hash FROM password_credentials ORDER BY user_id"
        )
        .await,
        [format!("argon2i:{ARGON2I}"), format!("argon2d:{ARGON2D}")]
    );
    assert_eq!(
        test.rejected(
            "INSERT INTO sessions (token_hash, user_id, kind, stage, origin, credential_version, \
                mfa_version, revocation_version, idle_expires_at, expires_at) \
             VALUES (sha256('session'::bytea), '10000000-0000-0000-0000-000000000001', \
                'browser', 'authenticated', '', 0, 0, 0, now() + interval '1 minute', now() + interval '1 minute')"
        )
        .await,
        CHECK_VIOLATION
    );
    assert_eq!(
        test.rejected(
            "INSERT INTO oidc_auth_flows (state_hash, nonce_hash, browser_hash, issuer, purpose, \
                encryption_version, encryption_algorithm, verifier_nonce, verifier_ciphertext, expires_at) \
             VALUES (sha256('state'::bytea), sha256('nonce'::bytea), sha256('browser'::bytea), '', \
                'sign_in', 1, 'aes-256-gcm', decode(repeat('00', 12), 'hex'), \
                decode(repeat('00', 17), 'hex'), now() + interval '10 minutes')"
        )
        .await,
        CHECK_VIOLATION
    );
    assert_eq!(
        test.text_column(
            "SELECT collation_name::text FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = 'oidc_auth_flows' AND column_name = 'issuer'"
        )
        .await,
        ["C"]
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn api_token_lifetime_uses_elapsed_time_in_every_session_timezone() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    // The endpoints are 8,784 elapsed hours apart. In New York they are
    // 01:30 standard time and 02:30 daylight time, a different calendar span.
    for zone in ["UTC", "America/New_York"] {
        let mut transaction = test.db.pool().begin().await.expect("begin token test");
        sqlx::query("SELECT set_config('TimeZone', $1, true)")
            .bind(zone)
            .execute(&mut *transaction)
            .await
            .expect("set the transaction timezone");
        sqlx::query(
            "INSERT INTO api_tokens (id, token_hash, display_prefix, kind, user_id, name, created_at, expires_at) \
             VALUES (gen_random_uuid(), sha256('token'::bytea), 'example0', 'pat', \
                 '10000000-0000-0000-0000-000000000001', 'Example', \
                 '2024-03-10 06:30:00+00', '2025-03-11 06:30:00+00')",
        )
        .execute(&mut *transaction)
        .await
        .expect("the fixed lifetime boundary is accepted");
        let error =
            sqlx::query("UPDATE api_tokens SET expires_at = expires_at + interval '1 second'")
                .execute(&mut *transaction)
                .await
                .expect_err("an extra second exceeds the lifetime bound");
        let error = error.as_database_error().expect("a PostgreSQL error");
        assert_eq!(error.code().as_deref(), Some(CHECK_VIOLATION));
        assert_eq!(error.constraint(), Some("api_tokens_ck_times"));
        transaction
            .rollback()
            .await
            .expect("discard the test token");
    }
}

async fn wait_for_row_lock(blocker: &mut PgConnection, waiter_pid: i32) {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let waiting: bool =
                sqlx::query_scalar("SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))")
                    .bind(waiter_pid)
                    .fetch_one(&mut *blocker)
                    .await
                    .expect("inspect the waiting backend");
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the second connection must wait on the first");
}

const OPEN_CHALLENGE: &str = "SELECT consume_device_challenge(\
    'd0000000-0000-0000-0000-000000000001', sha256('open'::bytea))";
const DEADLINE_CHALLENGE: &str = "SELECT consume_device_challenge(\
    'd0000000-0000-0000-0000-000000000001', sha256('deadline'::bytea))";

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn device_state_rejects_invalid_transitions_and_waiting_challenges_recheck_state() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("fixtures/model/devices.sql")).await;

    let mut first = test
        .db
        .pool()
        .begin()
        .await
        .expect("begin first consumption");
    let mut second = test
        .db
        .pool()
        .begin()
        .await
        .expect("begin second consumption");
    let waiter_pid = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
        .fetch_one(&mut *second)
        .await
        .expect("identify the second connection");
    sqlx::query("CREATE TEMP TABLE device_challenges (dummy integer) ON COMMIT DROP")
        .execute(&mut *first)
        .await
        .expect("create a table that could shadow an unqualified challenge table");
    assert!(
        sqlx::query_scalar::<_, bool>(OPEN_CHALLENGE)
            .fetch_one(&mut *first)
            .await
            .expect("consume the open challenge")
    );
    let (replay, ()) = tokio::join!(
        sqlx::query_scalar::<_, bool>(OPEN_CHALLENGE).fetch_one(&mut *second),
        async {
            wait_for_row_lock(&mut first, waiter_pid).await;
            first.commit().await.expect("commit the first consumption");
        },
    );
    assert!(!replay.expect("the waiting attempt sees the consumption"));
    second.commit().await.expect("end the replay transaction");

    test.run(
        "WITH deadline AS (SELECT clock_timestamp() + interval '5 seconds' AS expires_at) \
         INSERT INTO device_challenges (challenge_hash, device_id, issued_at, expires_at) \
         SELECT sha256('deadline'::bytea), 'd0000000-0000-0000-0000-000000000001', \
            expires_at - interval '60 seconds', expires_at FROM deadline",
    )
    .await;
    let mut first = test.db.pool().begin().await.expect("begin challenge lock");
    sqlx::query(
        "SELECT 1 FROM device_challenges WHERE challenge_hash = sha256('deadline'::bytea) FOR UPDATE",
    )
    .execute(&mut *first)
    .await
    .expect("lock the challenge before the deadline");
    let mut second = test
        .db
        .pool()
        .begin()
        .await
        .expect("begin a waiting consumption");
    let (waiter_pid, started_before): (i32, bool) = sqlx::query_as(
        "SELECT pg_backend_pid(), clock_timestamp() < expires_at FROM device_challenges \
         WHERE challenge_hash = sha256('deadline'::bytea)",
    )
    .fetch_one(&mut *second)
    .await
    .expect("identify the waiter and check the challenge is open");
    assert!(started_before);
    let (expired, ()) = tokio::join!(
        sqlx::query_scalar::<_, bool>(DEADLINE_CHALLENGE).fetch_one(&mut *second),
        async {
            wait_for_row_lock(&mut first, waiter_pid).await;
            assert!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT clock_timestamp() < expires_at FROM device_challenges \
                     WHERE challenge_hash = sha256('deadline'::bytea)",
                )
                .fetch_one(&mut *first)
                .await
                .expect("check that the blocked consumption is waiting across the deadline")
            );
            sqlx::query(
                "SELECT pg_sleep(GREATEST(0, extract(epoch FROM expires_at - clock_timestamp()))::double precision + 0.01) \
                 FROM device_challenges WHERE challenge_hash = sha256('deadline'::bytea)",
            )
            .execute(&mut *first)
            .await
            .expect("hold the challenge lock through expiry");
            first.commit().await.expect("release the challenge lock");
        },
    );
    assert!(!expired.expect("the waiting attempt sees the expired challenge"));
    second.commit().await.expect("end the expiry transaction");
    assert_eq!(
        test.number(
            "SELECT count(*) FROM device_challenges \
             WHERE challenge_hash = sha256('deadline'::bytea) AND consumed_at IS NULL"
        )
        .await,
        1
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn pairing_completion_uses_wall_time_after_the_row_lock() {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, include_str!("fixtures/model/devices.sql")).await;
    run_model_fixture(
        &test,
        "WITH deadline AS (SELECT clock_timestamp() - interval '9 minutes 55 seconds' AS created_at) \
         INSERT INTO pairing_requests (pairing_hash, user_code_hash, public_key, name, platform, arch, \
            client_version, created_at, expires_at) \
         SELECT sha256('deadline'::bytea), sha256('deadline code'::bytea), sha256('second public key'::bytea), \
            'Second device', 'linux', 'x86_64', '1', created_at, created_at + interval '10 minutes' FROM deadline;
         UPDATE pairing_requests SET state = 'approved', user_id = '10000000-0000-0000-0000-000000000001', \
            credential_version = 0, mfa_version = 0, revocation_version = 0 \
            WHERE pairing_hash = sha256('deadline'::bytea);",
    )
    .await;
    let mut first = test.db.pool().begin().await.expect("begin pairing lock");
    sqlx::query(
        "SELECT 1 FROM pairing_requests WHERE pairing_hash = sha256('deadline'::bytea) FOR UPDATE",
    )
    .execute(&mut *first)
    .await
    .expect("lock the approved request before expiry");
    let mut second = test
        .db
        .pool()
        .begin()
        .await
        .expect("begin pairing completion");
    let (waiter_pid, started_before): (i32, bool) = sqlx::query_as(
        "SELECT pg_backend_pid(), now() < expires_at FROM pairing_requests \
         WHERE pairing_hash = sha256('deadline'::bytea)",
    )
    .fetch_one(&mut *second)
    .await
    .expect("identify the waiter and check its transaction started before expiry");
    assert!(started_before);
    let (completed, ()) = tokio::join!(
        sqlx::query(
            "UPDATE pairing_requests SET state = 'completed', completed_at = now(), \
                device_id = 'd0000000-0000-0000-0000-000000000002' \
             WHERE pairing_hash = sha256('deadline'::bytea)",
        )
        .execute(&mut *second),
        async {
            wait_for_row_lock(&mut first, waiter_pid).await;
            assert!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT clock_timestamp() < expires_at FROM pairing_requests \
                     WHERE pairing_hash = sha256('deadline'::bytea)",
                )
                .fetch_one(&mut *first)
                .await
                .expect("check that the blocked completion is waiting across the deadline")
            );
            sqlx::query(
                "SELECT pg_sleep(GREATEST(0, extract(epoch FROM expires_at - clock_timestamp()))::double precision + 0.01) \
                 FROM pairing_requests WHERE pairing_hash = sha256('deadline'::bytea)",
            )
            .execute(&mut *first)
            .await
            .expect("hold the pairing request lock through expiry");
            first
                .commit()
                .await
                .expect("release the pairing request lock");
        },
    );
    let error = completed.expect_err("the request expired while waiting");
    let error = error.as_database_error().expect("a PostgreSQL error");
    assert_eq!(error.code().as_deref(), Some(CHECK_VIOLATION));
    second.rollback().await.expect("end the failed transaction");
    assert_eq!(
        test.number(
            "SELECT count(*) FROM pairing_requests WHERE pairing_hash = sha256('deadline'::bytea) \
             AND state = 'approved' AND completed_at IS NULL AND device_id IS NULL"
        )
        .await,
        1
    );
}
