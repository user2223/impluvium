// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Backups against a real PostgreSQL server with the real `pg_dump` and `pg_restore`.
//!
//! Every test needs a server and the PostgreSQL client tools of a version at least as new as the
//! server, and is ignored in a normal test run. Run them with
//!
//! ```text
//! IMPLUVIUM_TEST_DATABASE_URL=postgres://USER:PASSWORD@HOST:5432/postgres \
//!   cargo test -p server-db --test server_db_backup -- --ignored --test-threads=1
//! ```
//!
//! The user must be allowed to create and drop databases. Each test creates its own databases and
//! drops them at the end, also when the test fails.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use server_db::backup::{
    BackupContext, BackupError, BackupKind, BackupMode, BackupOutcome, ToolFailure, ToolPaths,
    backup_before_migration, backup_manual,
};
use server_db::domain::ports::objects::{CleanupLimit, CleanupReport, ObjectCleanup, ObjectStore};
use server_db::domain::record_id::ObjectId;
use server_db::instance::{DataMarker, InstanceId, LAYOUT_VERSION, read_marker, write_marker};
use server_db::start_guard::{
    IdentityRefusal, InstanceKeys, KeyError, LoadedKeys, PublicKeys, StartError, StartKind,
    StartOptions, start,
};
use server_db::{Database, DatabaseUrl, FileObjectStore, PoolOptions};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

const URL_VARIABLE: &str = "IMPLUVIUM_TEST_DATABASE_URL";

/// Public synthetic known-answer values of the protocol vectors: the instance key 00 01 .. 1f and
/// the content public key and key identifier derived from it.
const CONTENT_PUBLIC_KEY: &str = "5f5603361a832deb6ae7edfbafa292396c2158650ae6d267fd10416f8eb36e8d";
const CONTENT_KEY_ID: &str = "e3176bf3bff6f8e7";
const TICKET_KEY_ID: &str = "417b006e05e6fbee";
const INSTANCE_ID: &str = "0b3c1e9a-0000-4000-8000-000000000001";

fn unhex<const N: usize>(text: &str) -> [u8; N] {
    assert_eq!(text.len(), N * 2);
    std::array::from_fn(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap())
}

fn public_keys() -> PublicKeys {
    PublicKeys {
        content_public_key: unhex(CONTENT_PUBLIC_KEY),
        content_key_id: unhex(CONTENT_KEY_ID),
        ticket_key_id: unhex(TICKET_KEY_ID),
    }
}

struct FixtureKeys<'a>(&'a Path);

impl InstanceKeys for FixtureKeys<'_> {
    fn existing(&self) -> Result<Option<LoadedKeys>, KeyError> {
        let bytes = fs::read(self.0.join("instance.key"))
            .map_err(|_| KeyError::new("the fixture key could not be read"))?;
        let instance_key = std::array::from_fn(|index| index as u8);
        if bytes.as_slice() != instance_key.as_slice() {
            return Err(KeyError::new(
                "the fixture key differs from the known-answer key",
            ));
        }
        Ok(Some(LoadedKeys {
            public: public_keys(),
            instance_key,
        }))
    }

    fn create(&self) -> Result<PublicKeys, KeyError> {
        panic!("this fixture always uses its existing key")
    }
}

fn admin_url() -> String {
    match std::env::var("IMPLUVIUM_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => panic!(
            "{URL_VARIABLE} is not set: these tests need a PostgreSQL server \
             and must not pass without one"
        ),
    }
}

/// Replaces the database name at the end of a URL without a query.
fn with_database(url: &str, name: &str) -> String {
    let (head, _) = url
        .rsplit_once('/')
        .expect("the URL ends in a database name");
    format!("{head}/{name}")
}

/// libpq environment for `scheme://user:password@host:port/name`; the test URL has this plain form.
fn connection_environment(url: &str) -> Vec<(&'static str, String)> {
    let rest = url.split_once("://").expect("a URL with a scheme").1;
    let (authority, _) = rest.split_once('/').expect("a database name");
    let (userinfo, host_port) = authority.rsplit_once('@').expect("credentials");
    let (user, password) = userinfo.split_once(':').expect("a password");
    let (host, port) = host_port.rsplit_once(':').expect("a port");
    vec![
        ("PGUSER", user.to_owned()),
        ("PGPASSWORD", password.to_owned()),
        ("PGHOST", host.to_owned()),
        ("PGPORT", port.to_owned()),
    ]
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn unique(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_nanos();
    format!(
        "{prefix}_{}_{nanos:x}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    )
}

/// Drops a database when it goes out of scope, also during a panic.
struct DropDatabase {
    admin_url: String,
    name: String,
}

impl Drop for DropDatabase {
    fn drop(&mut self) {
        let admin_url = self.admin_url.clone();
        let name = self.name.clone();
        let _ = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime to drop the test database");
            let cleanup = async {
                if let Ok(mut connection) = PgConnection::connect(&admin_url).await {
                    let statement = format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)");
                    let _ = sqlx::query(AssertSqlSafe(statement))
                        .execute(&mut connection)
                        .await;
                }
            };
            let _ = runtime.block_on(tokio::time::timeout(Duration::from_secs(10), cleanup));
        })
        .join();
    }
}

async fn create_database() -> (String, String, DropDatabase) {
    let admin_url = admin_url();
    let name = unique("impluvium_backup_test");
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
    (with_database(&admin_url, &name), name, guard)
}

async fn connect(url: &str) -> Database {
    let options = PoolOptions {
        max_connections: 2,
        ..PoolOptions::default()
    };
    Database::connect(&DatabaseUrl::new(url), &options)
        .await
        .expect("the pool connects")
}

/// A migrated database with the instance identity and the content key binding of the known-answer
/// key, and a data directory that holds the key and the marker.
struct Instance {
    url: String,
    data: PathBuf,
    key: [u8; 32],
    _drop: DropDatabase,
}

/// The files of an object and of one in the trash.
const OBJECT: &str = "50000000-0000-0000-0000-000000000001";
const TRASHED: &str = "50000000-0000-0000-0000-000000000002";

impl Instance {
    async fn new() -> Self {
        let (url, _name, guard) = create_database().await;
        let db = connect(&url).await;
        db.migrate().await.expect("the migrations apply");
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO instance_identity (instance_id, layout_version) VALUES ('{INSTANCE_ID}', 1)"
        )))
        .execute(db.pool())
        .await
        .expect("the identity is inserted");
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO content_key_binding (key_id, public_key, algorithm) \
             VALUES (decode('{CONTENT_KEY_ID}', 'hex'), decode('{CONTENT_PUBLIC_KEY}', 'hex'), 'ed25519')"
        )))
        .execute(db.pool())
        .await
        .expect("the binding is inserted");
        sqlx::query(
            "INSERT INTO ticket_key_generation (generation, key_id, switch_at) VALUES (1, $1, now())",
        )
        .bind(public_keys().ticket_key_id.to_vec())
        .execute(db.pool())
        .await
        .expect("the ticket binding is inserted");
        sqlx::query(
            "INSERT INTO instance_initialisation (state, completed_at) VALUES ('completed', now())",
        )
        .execute(db.pool())
        .await
        .expect("the instance is marked complete");
        sqlx::raw_sql(AssertSqlSafe(format!(
            "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility)
                VALUES ('{OBJECT}', sha256('picture'), 7, 'image/png', 'game_image', 'public');
             UPDATE server_settings SET logo_object_id = '{OBJECT}';
             INSERT INTO trashed_objects VALUES ('{TRASHED}', sha256('old picture'), 11, now());"
        )))
        .execute(db.pool())
        .await
        .expect("the objects are recorded");
        db.close().await;

        let data = std::env::temp_dir().join(unique("impluvium-backup-data"));
        fs::create_dir_all(&data).expect("a data directory");
        let key: [u8; 32] = std::array::from_fn(|index| index as u8);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        std::io::Write::write_all(&mut options.open(data.join("instance.key")).unwrap(), &key)
            .unwrap();
        write_marker(
            &data,
            &DataMarker {
                instance_id: InstanceId::parse(INSTANCE_ID).unwrap(),
                layout_version: LAYOUT_VERSION,
            },
        )
        .unwrap();
        let shard = data.join("objects/50");
        fs::create_dir_all(&shard).expect("a directory for objects");
        fs::write(shard.join(OBJECT), "picture").expect("an object");
        fs::create_dir(data.join("trash")).expect("the trash");
        fs::write(data.join("trash").join(TRASHED), "old picture").expect("a trashed object");
        Self {
            url,
            data,
            key,
            _drop: guard,
        }
    }

    fn context(&self, kind: BackupKind, database_url: &DatabaseUrl) -> BackupContextOwner {
        BackupContextOwner {
            url: database_url.clone(),
            kind,
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.data);
    }
}

/// Holds what a [`BackupContext`] borrows from the URL.
struct BackupContextOwner {
    url: DatabaseUrl,
    kind: BackupKind,
}

impl BackupContextOwner {
    fn with<'a>(&'a self, instance: &'a Instance, tools: Option<ToolPaths>) -> BackupContext<'a> {
        BackupContext {
            database_url: &self.url,
            data_dir: &instance.data,
            instance_key: &instance.key,
            kind: self.kind.clone(),
            mode: BackupMode::Auto,
            timeout: Duration::from_secs(120),
            tools,
        }
    }
}

fn pre(from: &str, to: &str) -> BackupKind {
    BackupKind::PreMigration {
        from: from.to_owned(),
        to: to.to_owned(),
    }
}

fn entries(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("a readable directory")
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".lock")
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// A restore succeeded, or it exited with status 1 because a client of version 17 or newer sent
/// `SET transaction_timeout`, which servers older than 17 reject. That one error is harmless: the
/// data is restored, and the data assertions below check it. Any other error fails.
fn restore_outcome_is_acceptable(
    status: &std::process::ExitStatus,
    stderr: &str,
    server_major: u32,
) -> bool {
    if status.success() {
        return true;
    }
    if status.code() != Some(1) || server_major >= 17 {
        return false;
    }
    let mut saw_error = false;
    for line in stderr.lines() {
        let lower = line.to_lowercase();
        if lower.contains("errors ignored on restore") {
            if !line.trim_end().ends_with(": 1") {
                return false;
            }
        } else if lower.contains("error") {
            if !lower.contains("transaction_timeout") {
                return false;
            }
            saw_error = true;
        }
    }
    saw_error
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL) and the PostgreSQL client tools"]
async fn a_manual_backup_restores_and_operator_sets_require_a_readable_archive() {
    let instance = Instance::new().await;
    let owner = instance.context(BackupKind::Manual, &DatabaseUrl::new(&instance.url));
    let context = owner.with(&instance, None);
    let public = public_keys();
    let adapter = FixtureKeys(&instance.data);
    let running = start(&StartOptions::new(&owner.url, &instance.data, &adapter))
        .await
        .expect("the instance starts");
    assert!(matches!(
        backup_manual(&context, &public).await,
        Err(StartError::AnotherServerOwns)
    ));
    running.owner.release().await;
    let mut wrong = public.clone();
    wrong.content_key_id[0] ^= 1;
    assert!(matches!(
        backup_manual(&context, &wrong).await,
        Err(StartError::Identity(IdentityRefusal::KeyMismatch))
    ));
    assert!(!instance.data.join("backups").exists());

    let set = backup_manual(&context, &public)
        .await
        .expect("the backup succeeds");

    let backups = instance.data.join("backups");
    assert_eq!(entries(&backups), [set.name.as_str()]);
    assert_eq!(
        entries(&set.path),
        [
            ".impluvium-instance",
            "database.dump",
            "instance.key",
            "manifest.json",
            "objects",
            "trash"
        ]
    );
    let object = set.path.join("objects/50").join(OBJECT);
    assert_eq!(fs::read(&object).unwrap(), b"picture");
    assert_eq!(mode(&backups), 0o700);
    assert_eq!(mode(&set.path), 0o700);
    for file in entries(&set.path) {
        let directory = file == "objects" || file == "trash";
        let expected = if directory { 0o700 } else { 0o600 };
        assert_eq!(mode(&set.path.join(&file)), expected, "{file}");
    }
    assert_eq!(
        fs::read(set.path.join("instance.key")).unwrap(),
        instance.key
    );
    let manifest = fs::read_to_string(set.path.join("manifest.json")).unwrap();
    for expected in [
        "\"kind\": \"manual\"".to_owned(),
        format!("\"instance_id\": \"{INSTANCE_ID}\""),
        "\"layout_version\": 1".to_owned(),
        "\"journal_format\": 0".to_owned(),
        "\"name\": \"database.dump\"".to_owned(),
    ] {
        assert!(manifest.contains(&expected), "{expected} in {manifest}");
    }
    assert!(
        !manifest.contains("disposable"),
        "no password in the manifest"
    );

    // Restore into a new database; the connection settings travel in the environment only.
    let (restored_url, restored_name, _guard) = create_database().await;
    let mut restore = Command::new("pg_restore");
    restore
        .arg("--no-owner")
        .arg(format!("--dbname={restored_name}"))
        .arg(set.path.join("database.dump"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (name, value) in connection_environment(&admin_url()) {
        restore.env(name, value);
    }
    let output = restore.output().expect("pg_restore starts");

    let restored = connect(&restored_url).await;
    let version: String = sqlx::query_scalar("SHOW server_version_num")
        .fetch_one(restored.pool())
        .await
        .expect("the server version is readable");
    let server_major = version.trim().parse::<u32>().expect("a version number") / 10_000;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        restore_outcome_is_acceptable(&output.status, &stderr, server_major),
        "pg_restore failed: {}\n{stderr}",
        output.status
    );
    let restored_data = instance.data.join("restored-data");
    fs::create_dir(&restored_data).unwrap();
    let copy = Command::new("cp")
        .arg("-a")
        .arg(set.path.join("instance.key"))
        .arg(set.path.join(".impluvium-instance"))
        .arg(set.path.join("objects"))
        .arg(set.path.join("trash"))
        .arg(&restored_data)
        .status()
        .expect("cp starts");
    assert!(copy.success());
    for name in ["instance.key", ".impluvium-instance"] {
        let source = fs::metadata(instance.data.join(name)).unwrap();
        let target = fs::metadata(restored_data.join(name)).unwrap();
        assert_eq!(source.len(), target.len());
        assert_eq!(source.modified().unwrap(), target.modified().unwrap());
    }
    let marker = read_marker(&restored_data).unwrap().unwrap();
    let instance_id: String = sqlx::query_scalar("SELECT instance_id::text FROM instance_identity")
        .fetch_one(restored.pool())
        .await
        .expect("the identity was restored");
    assert_eq!(instance_id, marker.instance_id.as_str());
    let public_key: String =
        sqlx::query_scalar("SELECT encode(public_key, 'hex') FROM content_key_binding")
            .fetch_one(restored.pool())
            .await
            .expect("the binding was restored");
    let key_id: String =
        sqlx::query_scalar("SELECT encode(key_id, 'hex') FROM content_key_binding")
            .fetch_one(restored.pool())
            .await
            .expect("the binding was restored");
    assert_eq!(public_key, CONTENT_PUBLIC_KEY);
    assert_eq!(key_id, CONTENT_KEY_ID);
    let settings: i64 =
        sqlx::query_scalar("SELECT count(*) FROM server_settings WHERE server_name = 'impluvium'")
            .fetch_one(restored.pool())
            .await
            .expect("the settings seed was restored");
    assert_eq!(settings, 1);
    let removal = sqlx::query("TRUNCATE server_settings")
        .execute(restored.pool())
        .await
        .expect_err("the restored settings trigger protects the singleton");
    assert_eq!(
        removal
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );
    restored.close().await;
    let restored_database = connect(&restored_url).await;
    let restored_url = DatabaseUrl::new(restored_url);
    let adapter = FixtureKeys(&restored_data);
    let restored = start(&StartOptions::new(&restored_url, &restored_data, &adapter))
        .await
        .expect("the restored instance starts");
    assert_eq!(restored.report.kind, StartKind::Normal);
    restored.owner.release().await;

    // Every object and the trash are complete again, and the cleanup goes on.
    let store = FileObjectStore::new(restored_database, &restored_data);
    let report = store.clean_up(CleanupLimit::Respect).await;
    assert_eq!(report, Ok(CleanupReport::default()));
    let id = ObjectId::parse(OBJECT).expect("an object id");
    let mut object = store.open(id).await.expect("open").expect("the object");
    assert_eq!(object.next().await, Ok(Some(b"picture".to_vec())));

    assert_operator_archive_readability(&instance).await;
}

async fn assert_operator_archive_readability(instance: &Instance) {
    let url = DatabaseUrl::new(&instance.url);
    let owner = instance.context(pre("1", "2"), &url);
    let mut context = owner.with(instance, None);
    let BackupOutcome::Created(good) = backup_before_migration(&context, &public_keys())
        .await
        .expect("an automatic set for the locked instance")
    else {
        panic!("expected an automatic set");
    };

    let fixture = instance.data.join("operator-set");
    assert!(
        Command::new("cp")
            .arg("-a")
            .arg(&good.path)
            .arg(&fixture)
            .status()
            .expect("cp starts")
            .success()
    );
    let script_path = instance.data.join("operator-backup");
    let mut script = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&script_path)
        .unwrap();
    script
        .write_all(b"#!/bin/sh\nset -e\ncp -a -- \"$1\" \"$2.work\"\nmv -- \"$2.work\" \"$2\"\n")
        .unwrap();
    drop(script);
    context.mode = BackupMode::Command(vec![
        script_path.to_str().unwrap().to_owned(),
        fixture.to_str().unwrap().to_owned(),
    ]);
    let verified = backup_before_migration(&context, &public_keys())
        .await
        .expect("the valid operator set is accepted");
    assert!(
        matches!(verified, BackupOutcome::Operator(_)),
        "{verified:?}"
    );

    let backups = instance.data.join("backups");
    let before = entries(&backups);
    let archive = fixture.join("database.dump");
    let full = fs::read(&archive).unwrap();
    let magic = b"PGDMP";
    assert!(full.starts_with(magic));
    for (reason, bytes) in [
        ("truncated custom archive", &full[..magic.len()]),
        ("garbage archive", b"not a PostgreSQL archive".as_slice()),
    ] {
        fs::write(&archive, bytes).unwrap();

        // Update the manifest so the invalid archive reaches the pg_restore check.
        let stat = fs::metadata(&archive).unwrap();
        let mtime_ns = stat.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
        let mtime_ns = i64::try_from(mtime_ns.as_nanos()).unwrap();
        let digest = Sha256::digest(bytes);
        let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let manifest_path = fixture.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        let entry = manifest["files"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["name"] == "database.dump")
            .unwrap();
        entry["size"] = stat.len().into();
        entry["mtime_ns"] = mtime_ns.into();
        entry["sha256"] = hash.into();
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        let error = backup_before_migration(&context, &public_keys())
            .await
            .expect_err(reason);
        assert!(
            matches!(error, StartError::Backup(BackupError::InvalidDump)),
            "{reason}: {error}"
        );
        assert_eq!(entries(&backups), before);
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL) and the PostgreSQL client tools"]
async fn four_pre_migration_backups_keep_the_three_newest_and_every_manual_set() {
    let instance = Instance::new().await;
    let url = DatabaseUrl::new(&instance.url);
    let manual = backup_manual(
        &instance
            .context(BackupKind::Manual, &url)
            .with(&instance, None),
        &public_keys(),
    )
    .await
    .expect("the manual backup succeeds");
    let mut created = Vec::new();
    for number in 1..=4 {
        let owner = instance.context(
            pre(&format!("{number:04}"), &format!("{:04}", number + 1)),
            &url,
        );
        match backup_before_migration(&owner.with(&instance, None), &public_keys())
            .await
            .expect("the backup succeeds")
        {
            BackupOutcome::Created(set) => created.push(set),
            other => panic!("expected a set, got {other:?}"),
        }
    }
    assert_eq!(created[3].removed, [created[0].name.clone()]);
    let mut expected: Vec<String> = created[1..].iter().map(|set| set.name.clone()).collect();
    expected.push(manual.name);
    expected.sort();
    assert_eq!(entries(&instance.data.join("backups")), expected);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL) and the PostgreSQL client tools"]
async fn a_missing_object_directory_fails_the_backup() {
    let instance = Instance::new().await;
    fs::remove_dir_all(instance.data.join("objects")).unwrap();
    let owner = instance.context(BackupKind::Manual, &DatabaseUrl::new(&instance.url));
    let result = backup_manual(&owner.with(&instance, None), &public_keys()).await;
    assert!(matches!(result, Err(StartError::Backup(_))));
    let backups = instance.data.join("backups");
    assert!(!backups.exists() || entries(&backups).is_empty());
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL) and the PostgreSQL client tools"]
async fn a_missing_tool_fails_and_the_previous_set_survives() {
    let instance = Instance::new().await;
    let url = DatabaseUrl::new(&instance.url);
    let first = backup_manual(
        &instance
            .context(BackupKind::Manual, &url)
            .with(&instance, None),
        &public_keys(),
    )
    .await
    .expect("the first backup succeeds");
    let before = entries(&first.path);

    let tools = ToolPaths {
        pg_dump: PathBuf::from("/nonexistent-impluvium-dir/pg_dump"),
        pg_restore: PathBuf::from("/nonexistent-impluvium-dir/pg_restore"),
    };
    let owner = instance.context(BackupKind::Manual, &url);
    let error = backup_manual(&owner.with(&instance, Some(tools)), &public_keys())
        .await
        .expect_err("a missing tool fails the backup");
    assert!(
        matches!(
            error,
            StartError::Backup(BackupError::Tool {
                reason: ToolFailure::Missing,
                ..
            })
        ),
        "{error}"
    );
    assert_eq!(
        entries(&instance.data.join("backups")),
        [first.name.as_str()]
    );
    assert_eq!(entries(&first.path), before);
}
