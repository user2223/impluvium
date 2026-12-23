// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The cleanup of unused objects: what it takes, what it leaves alone, and
//! that it can stop anywhere.

use std::fs::{self, File};
use std::path::PathBuf;
use std::time::SystemTime;

use server_db::FileObjectStore;
use server_db::domain::ports::objects::{
    CleanupLimit, CleanupReport, Listing, ObjectCleanup, ObjectStore,
};

use super::objects::{DataDir, icon, stage};
use super::*;

/// Every column that refers to an object, with a statement that makes a use of
/// the object `$`. The fixture already uses objects in the other three.
const USES: [(&str, &str); 12] = [
    ("articles.image_object_id", "INSERT INTO articles (id, title, description, content, image_object_id)
        VALUES (gen_random_uuid(), '', '', '', $)"),
    ("companies.banner_object_id", "UPDATE companies SET banner_object_id = $"),
    ("companies.logo_object_id", "UPDATE companies SET logo_object_id = $"),
    ("game_images.object_id", ""),
    ("games.banner_object_id", "UPDATE games SET banner_object_id = $"),
    ("games.cover_object_id", "UPDATE games SET cover_object_id = $"),
    ("games.icon_object_id", "UPDATE games SET icon_object_id = $"),
    ("save_slot_revisions.object_id", ""),
    ("screenshots.object_id", ""),
    ("server_settings.logo_object_id", "UPDATE server_settings SET logo_object_id = $"),
    ("users.avatar_object_id", "UPDATE users SET avatar_object_id = $"),
    ("versions.manifest_object_id", "UPDATE versions SET manifest_object_id = $, manifest_id = sha256(''),
        manifest_format = 3, descriptor_revision = 1, manifest_size = 1, file_count = 0, total_size = 0,
        chunk_count = 0 WHERE name = 'Original'"),
];

const OLD: &str = "UPDATE stored_objects SET created_at = now() - interval '8 days'";

async fn clean_up(store: &FileObjectStore, limit: CleanupLimit) -> CleanupReport {
    store.clean_up(limit).await.expect("a cleanup")
}

/// Records an object that the icon of the game used for a moment.
async fn unused(test: &TestDb, store: &FileObjectStore) -> ObjectId {
    let mut transaction = begin(test).await;
    let staged = stage(store).await;
    let id = transaction.add_object(staged).await.expect("record");
    for images in [icon(id), GameImages::default()] {
        let change = transaction.set_game_images(game(EMULATOR), &images).await;
        assert_eq!(change, Ok(Change::Changed));
    }
    transaction.commit().await.expect("commit");
    id
}

fn trashed(data: &DataDir, id: ObjectId) -> PathBuf {
    data.0.join("trash").join(id.to_string())
}

fn listing(names: &[String]) -> Listing {
    let mut listing = Listing::default();
    names.iter().for_each(|name| listing.add(name));
    listing
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn every_use_protects_an_object_also_in_the_archive() {
    let test = with_relationships().await;
    let columns = test
        .text_column(
            "SELECT c.conrelid::regclass::text || '.' || a.attname FROM pg_constraint c \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1] \
             WHERE c.contype = 'f' AND c.confrelid = 'stored_objects'::regclass ORDER BY 1",
        )
        .await;
    assert_eq!(columns, USES.map(|(column, _)| column));
    for (_, sql) in USES.iter().filter(|(_, sql)| !sql.is_empty()) {
        test.run(
            "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility) \
             VALUES (gen_random_uuid(), sha256(''), 1, 'image/png', 'game_image', 'public')",
        )
        .await;
        let newest = "(SELECT id FROM stored_objects ORDER BY created_at DESC LIMIT 1)";
        test.run(&sql.replace('$', newest)).await;
    }
    test.run(OLD).await;
    archive(&test, source_record()).await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    // Two saves, two images and the screenshot of the fixture, and nine new ones.
    let count = test.number("SELECT count(*) FROM stored_objects").await;
    assert_eq!(count, 14);
    assert_eq!(clean_up(&store, CleanupLimit::Ignore).await.trashed, 0);
    assert_eq!(test.number("SELECT count(*) FROM stored_objects").await, 14);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_unused_object_waits_in_the_trash_before_it_goes() {
    let test = with_relationships().await;
    test.run("UPDATE stored_objects SET created_at = now()")
        .await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let old = unused(&test, &store).await;
    let days = |days: u32| {
        format!(
            "UPDATE stored_objects SET created_at = now() - interval '{days} days' WHERE id = '{old}'"
        )
    };
    test.run(&days(6)).await;
    assert_eq!(clean_up(&store, CleanupLimit::Respect).await.trashed, 0);
    test.run(&days(8)).await;
    let young = unused(&test, &store).await;

    let report = clean_up(&store, CleanupLimit::Respect).await;
    assert_eq!(
        (report.trashed, report.removed, report.held_back),
        (1, 0, None)
    );
    assert!(matches!(store.open(old).await, Ok(None)));
    assert!(matches!(store.open(young).await, Ok(Some(_))));
    assert_eq!(data.files().len(), 1);
    assert!(trashed(&data, old).is_file());
    let just_now =
        "SELECT count(*) FROM trashed_objects WHERE trashed_at > now() - interval '1 hour'";
    assert_eq!(
        test.number(just_now).await,
        1,
        "the time in the trash starts now"
    );

    let days = |days: u32| {
        format!("UPDATE trashed_objects SET trashed_at = now() - interval '{days} days'")
    };
    test.run(&days(13)).await;
    assert_eq!(clean_up(&store, CleanupLimit::Respect).await.removed, 0);
    assert!(trashed(&data, old).is_file());
    test.run(&days(15)).await;
    assert_eq!(clean_up(&store, CleanupLimit::Respect).await.removed, 1);
    assert!(!trashed(&data, old).exists());
    assert_eq!(test.number("SELECT count(*) FROM trashed_objects").await, 0);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_cleanup_that_stopped_anywhere_is_completed_even_above_the_limit() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let mut ids = Vec::new();
    for _ in 0..4 {
        ids.push(unused(&test, &store).await);
    }
    // The records are replaced, and then the run stops: with nothing moved,
    // with a file moved, before an expired file is moved, and after an expired
    // file is removed.
    let [waiting, moved, expired, gone] = ids[..] else {
        panic!("four objects");
    };
    let place = |id: ObjectId| {
        data.files()
            .into_iter()
            .find(|path| path.ends_with(id.to_string()))
            .expect("a file")
    };
    fs::rename(place(moved), trashed(&data, moved)).expect("move a file");
    fs::remove_file(place(gone)).expect("remove a file");
    for (id, days) in [(waiting, 1), (moved, 1), (expired, 15), (gone, 15)] {
        test.run(&format!(
            "WITH gone AS (DELETE FROM stored_objects WHERE id = '{id}' RETURNING *)
             INSERT INTO trashed_objects SELECT id, sha256, size, now() - interval '{days} days' FROM gone"
        ))
        .await;
    }
    // More unused objects than the limit lets go at once.
    test.run(
        "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility) \
         SELECT gen_random_uuid(), sha256(''), 1, 'image/png', 'game_image', 'public' \
         FROM generate_series(1, 51)",
    )
    .await;
    test.run(OLD).await;

    let report = clean_up(&store, CleanupLimit::Respect).await;
    assert_eq!(
        (report.trashed, report.removed, report.held_back),
        (0, 2, Some(51))
    );
    assert_eq!(data.files().len(), 0);
    let mut left: Vec<PathBuf> = fs::read_dir(data.0.join("trash"))
        .expect("the trash")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    left.sort();
    let mut expected = [trashed(&data, waiting), trashed(&data, moved)];
    expected.sort();
    assert_eq!(left, expected);

    let report = clean_up(&store, CleanupLimit::Ignore).await;
    assert_eq!((report.trashed, report.held_back), (51, None));
    assert_eq!(clean_up(&store, CleanupLimit::Respect).await.trashed, 0);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn unknown_files_are_reported_and_never_removed() {
    let test = TestDb::migrated().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let long_ago = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
    let place = |name: &str, old: bool| {
        let path = data.0.join(name);
        let file = File::create(&path).expect("a file");
        if old {
            file.set_modified(long_ago).expect("an old file");
        }
        path
    };
    let files = [
        place("objects/aa/left-behind", true),
        place("objects/notes", true),
        place("trash/unknown", true),
        place("objects/bb/upload", false),
    ];
    let mut transaction = begin(&test).await;
    let staged = stage(&store).await;
    let id = transaction.add_object(staged).await.expect("record");
    transaction.commit().await.expect("commit");
    let path = data
        .files()
        .into_iter()
        .find(|path| path.ends_with(id.to_string()));
    fs::remove_file(path.expect("a file")).expect("lose the file");

    let mut report = clean_up(&store, CleanupLimit::Ignore).await;
    report.unknown.first.sort();
    let unknown = ["left-behind", "notes", "unknown"].map(str::to_owned);
    assert_eq!(
        report,
        CleanupReport {
            lost: listing(&[id.to_string()]),
            unknown: listing(&unknown),
            ..CleanupReport::default()
        }
    );
    assert!(files.iter().all(|path| path.exists()));
}
