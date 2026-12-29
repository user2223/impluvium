// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library ports against a real PostgreSQL server.

use std::collections::BTreeMap;
use std::time::Duration;

use server_db::ImportedIdentity;
use server_db::domain::data_model::{AgeRatingOrganization, GameKind, VersionKind, VersionStatus};
use server_db::domain::object::{ObjectPurpose, ObjectVisibility};
use server_db::domain::ports::StoreError;
use server_db::domain::ports::library::{
    ArchivableRecord, Archived, Change, GameFields, GameImages, GameScope, LibraryReader,
    LibrarySourceFields, LibraryTransaction, LibraryWriter, MetadataReference, NewGame, NewVersion,
    ReviewSummary,
};
use server_db::domain::record_id::{GameId, LibrarySourceId, ObjectId, VersionId};

use super::{RELATIONSHIPS, TestDb, run_model_fixture};

mod accounts;
mod archive;
mod cleanup;
mod collections;
mod edit;
mod instance;
mod invitations;
mod jobs;
mod lists;
mod manage;
mod news;
mod objects;
mod purge;
mod sources;

const SOURCE: &str = "20000000-0000-0000-0000-000000000001";
const GAME: &str = "30000000-0000-0000-0000-000000000001";
const EMULATOR: &str = "30000000-0000-0000-0000-000000000002";
const VERSION: &str = "40000000-0000-0000-0000-000000000001";
const EMULATOR_VERSION: &str = "40000000-0000-0000-0000-000000000002";
const SETUP_VERSION: &str = "40000000-0000-0000-0000-000000000003";
const FIRST_IMAGE: &str = "50000000-0000-0000-0000-000000000001";
const SECOND_IMAGE: &str = "50000000-0000-0000-0000-000000000002";
const SAVE_OBJECT: &str = "50000000-0000-0000-0000-000000000003";
const UNKNOWN: &str = "ffffffff-0000-0000-0000-000000000000";

/// 2001-01-01, as a time that no test transaction can produce by itself.
const PAST: i64 = 978_307_200_000_000;

fn source(id: &str) -> LibrarySourceId {
    LibrarySourceId::parse(id).expect("a source id")
}

fn game(id: &str) -> GameId {
    GameId::parse(id).expect("a game id")
}

/// All games, whatever ratings somebody may see.
const fn unrestricted(archived: Archived) -> GameScope {
    GameScope {
        archived,
        restricted_for: None,
    }
}

fn version(id: &str) -> VersionId {
    VersionId::parse(id).expect("a version id")
}

fn object(id: &str) -> ObjectId {
    ObjectId::parse(id).expect("an object id")
}

fn library() -> LibrarySourceFields {
    LibrarySourceFields {
        name: "Library".into(),
        root_path: "/library".into(),
    }
}

fn new_game(library_source_id: LibrarySourceId, path: &str) -> NewGame {
    NewGame {
        library_source_id,
        relative_path: path.into(),
        fields: GameFields::named("Example"),
    }
}

async fn begin(test: &TestDb) -> Box<dyn LibraryTransaction> {
    let writer: &dyn LibraryWriter = &test.db;
    writer
        .begin()
        .await
        .expect("write access and a transaction")
}

fn source_record() -> ArchivableRecord {
    ArchivableRecord::LibrarySource(source(SOURCE))
}

fn game_record() -> ArchivableRecord {
    ArchivableRecord::Game(game(GAME))
}

fn version_record() -> ArchivableRecord {
    ArchivableRecord::Version(version(VERSION))
}

async fn archive(test: &TestDb, record: ArchivableRecord) -> Change {
    let mut transaction = begin(test).await;
    let change = transaction.archive(record).await.expect("archive");
    transaction.commit().await.expect("commit");
    change
}

async fn restore(test: &TestDb, record: ArchivableRecord) -> Change {
    let mut transaction = begin(test).await;
    let change = transaction.restore(record).await.expect("restore");
    transaction.commit().await.expect("commit");
    change
}

async fn with_relationships() -> TestDb {
    let test = TestDb::migrated().await;
    run_model_fixture(&test, RELATIONSHIPS).await;
    test
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn new_records_receive_ids_times_and_defaults() {
    let test = TestDb::migrated().await;
    let mut transaction = begin(&test).await;
    let source_id = transaction
        .create_library_source(&library())
        .await
        .expect("create a source");
    let game_id = transaction
        .create_game(&new_game(source_id, "example"))
        .await
        .expect("create a game")
        .id();
    let second_id = transaction
        .create_game(&new_game(source_id, "second"))
        .await
        .expect("create a second game")
        .id();
    let version_id = transaction
        .create_version(&NewVersion {
            game_id,
            name: "First".into(),
            sort_key: "1".into(),
            kind: VersionKind::Game,
        })
        .await
        .expect("create a version");
    assert_ne!(game_id, second_id);
    let reader: &dyn LibraryReader = &test.db;
    assert_eq!(
        reader.game(game_id, unrestricted(Archived::Included)).await,
        Ok(None),
        "nothing is visible before the commit"
    );
    transaction.commit().await.expect("commit");

    let now = test
        .number("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
        .await;
    let stored = reader
        .library_source(source_id, Archived::Hidden)
        .await
        .expect("read the source")
        .expect("the source exists");
    assert_eq!((stored.id, stored.archived_at), (source_id, None));
    assert_eq!(stored.created_at, stored.updated_at);
    assert!((now - 60_000_000..=now).contains(&stored.created_at));

    let stored = reader
        .game(game_id, unrestricted(Archived::Hidden))
        .await
        .expect("read the game")
        .expect("the game exists");
    assert_eq!(stored.game.library_source_id, source_id);
    assert_eq!(stored.game.relative_path, "example");
    assert_eq!(stored.game.fields, GameFields::named("Example"));
    assert_eq!(stored.game.images, GameImages::default());
    assert_eq!(stored.game.entry_version, 0);
    assert_eq!(stored.game.created_at, stored.game.updated_at);
    assert_eq!(
        (stored.game.archived_at, stored.game.source_archived),
        (None, false)
    );
    assert!(stored.developers.is_empty() && stored.publishers.is_empty());
    assert!(stored.tags.is_empty() && stored.age_ratings.is_empty());
    assert!(stored.platforms.is_empty());
    assert_eq!(stored.reviews, ReviewSummary::default());

    let details = reader
        .version(version_id, Archived::Hidden)
        .await
        .expect("read the version")
        .expect("the version exists");
    assert_eq!(details.version.game_id, game_id);
    assert_eq!(details.version.status, VersionStatus::Pending);
    assert_eq!(details.version.manifest, None);
    assert_eq!(details.version.created_at, details.version.updated_at);
    assert!(details.launch_options.is_empty() && details.setup_steps.is_empty());
    assert!(details.dependencies.is_empty());
    assert_eq!(
        reader.game_versions(second_id, Archived::Hidden).await,
        Ok(Some(Vec::new())),
        "a game without versions is not a missing game"
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn every_change_advances_the_time_and_the_entry_version() {
    let test = with_relationships().await;
    let age = "UPDATE games SET created_at = '2001-01-01Z', updated_at = '2001-01-01Z'; \
        UPDATE versions SET created_at = '2001-01-01Z', updated_at = '2001-01-01Z'; \
        UPDATE library_sources SET created_at = '2001-01-01Z', updated_at = '2001-01-01Z'";
    let fields = GameFields {
        kind: GameKind::Game,
        name: "Renamed".into(),
        short_description: "Short".into(),
        description: "Long".into(),
        released_at: Some(-1),
        metadata: Some(MetadataReference {
            source: "Manual".into(),
            id: "1".into(),
        }),
        featured: true,
    };
    let images = GameImages {
        icon: Some(object(FIRST_IMAGE)),
        cover: Some(object(SECOND_IMAGE)),
        carousel: vec![
            object(SECOND_IMAGE),
            object(FIRST_IMAGE),
            object(SECOND_IMAGE),
        ],
        ..GameImages::default()
    };
    let reordered = GameImages {
        carousel: vec![
            object(FIRST_IMAGE),
            object(SECOND_IMAGE),
            object(SECOND_IMAGE),
        ],
        ..images.clone()
    };

    for (step, expected, entry_version) in [
        ("fields", Change::Changed, 1),
        ("fields", Change::Unchanged, 1),
        ("images", Change::Changed, 2),
        ("images", Change::Unchanged, 2),
        ("reordered", Change::Changed, 3),
    ] {
        run_model_fixture(&test, age).await;
        let mut transaction = begin(&test).await;
        let change = match step {
            "fields" => transaction.update_game(game(GAME), &fields).await,
            "images" => transaction.set_game_images(game(GAME), &images).await,
            _ => transaction.set_game_images(game(GAME), &reordered).await,
        };
        assert_eq!(change, Ok(expected), "{step}");
        transaction.commit().await.expect("commit");
        let stored = test
            .db
            .game(game(GAME), unrestricted(Archived::Hidden))
            .await
            .expect("read the game")
            .expect("the game exists");
        assert_eq!(stored.game.entry_version, entry_version, "{step}");
        assert_eq!(stored.game.created_at, PAST, "{step}");
        assert_eq!(
            stored.game.updated_at > PAST,
            expected == Change::Changed,
            "{step}"
        );
        assert_eq!(stored.game.fields, fields);
        match step {
            "images" => assert_eq!(stored.game.images, images),
            "reordered" => assert_eq!(stored.game.images, reordered),
            _ => {}
        }
    }

    run_model_fixture(&test, age).await;
    let mut transaction = begin(&test).await;
    let moved = LibrarySourceFields {
        name: "Library".into(),
        root_path: "/elsewhere".into(),
    };
    for expected in [Change::Changed, Change::Unchanged] {
        assert_eq!(
            transaction
                .update_library_source(source(SOURCE), &moved)
                .await,
            Ok(expected)
        );
        assert_eq!(
            transaction
                .set_version_sort_key(version(VERSION), "9")
                .await,
            Ok(expected)
        );
    }
    assert_eq!(
        transaction
            .update_library_source(source(UNKNOWN), &moved)
            .await,
        Ok(Change::NotFound)
    );
    assert_eq!(
        transaction.update_game(game(UNKNOWN), &fields).await,
        Ok(Change::NotFound)
    );
    assert_eq!(
        transaction.set_game_images(game(UNKNOWN), &images).await,
        Ok(Change::NotFound)
    );
    assert_eq!(
        transaction
            .set_version_sort_key(version(UNKNOWN), "9")
            .await,
        Ok(Change::NotFound)
    );
    transaction.commit().await.expect("commit");
    let stored = test
        .db
        .library_source(source(SOURCE), Archived::Hidden)
        .await
        .expect("read the source")
        .expect("the source exists");
    assert_eq!(stored.root_path, "/elsewhere");
    assert!(stored.created_at == PAST && stored.updated_at > PAST);
    let versions = test
        .db
        .game_versions(game(GAME), Archived::Hidden)
        .await
        .expect("read the versions")
        .expect("the game exists");
    let order: Vec<_> = versions.iter().map(|version| version.id).collect();
    assert_eq!(order, [version(SETUP_VERSION), version(VERSION)]);
    let times: Vec<_> = versions
        .iter()
        .map(|version| version.updated_at > PAST)
        .collect();
    assert_eq!(times, [false, true]);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn related_records_are_complete_and_ordered() {
    let test = with_relationships().await;
    run_model_fixture(
        &test,
        "INSERT INTO game_tags (id, name) VALUES \
            ('90000000-0000-0000-0000-000000000003', 'Arcade'), \
            ('90000000-0000-0000-0000-000000000002', 'Zen'), \
            ('90000000-0000-0000-0000-000000000004', 'Unrelated'); \
         INSERT INTO game_tag_links (game_id, tag_id) VALUES \
            ('30000000-0000-0000-0000-000000000001', '90000000-0000-0000-0000-000000000002'), \
            ('30000000-0000-0000-0000-000000000001', '90000000-0000-0000-0000-000000000003'); \
         INSERT INTO companies (id, metadata_source, metadata_id, metadata_original_query, name, \
            short_description, description, website, logo_object_id) VALUES \
            ('a0000000-0000-0000-0000-000000000003', 'Manual', '3', '', 'Example', '', '', '', NULL), \
            ('a0000000-0000-0000-0000-000000000002', 'Manual', '2', '', 'Alpha', 'Studio', '', '', \
                '50000000-0000-0000-0000-000000000001'); \
         INSERT INTO game_companies (game_id, company_id, role) VALUES \
            ('30000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000003', 'developer'), \
            ('30000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000002', 'developer'); \
         INSERT INTO game_age_ratings (id, game_id, organization, rating, rating_cover_url) VALUES \
            (gen_random_uuid(), '30000000-0000-0000-0000-000000000001', 'ACB', 'M', 'https://example.test/m'); \
         INSERT INTO game_ratings (id, game_id, metadata_source, metadata_id, review_count, review_rating) VALUES \
            (gen_random_uuid(), '30000000-0000-0000-0000-000000000001', 'Manual', 'two', 2147483647, 0.4); \
         INSERT INTO setup_steps (version_id, step_id, position, platform, executable, args, working_dir, env) VALUES \
            ('40000000-0000-0000-0000-000000000003', 'After', 5, 3, 'second', '{\"a b\",\"\"}', 'bin', \
                '{\"B\":\"2\",\"A\":\"\"}')",
    )
    .await;

    let stored = test
        .db
        .game(game(GAME), unrestricted(Archived::Hidden))
        .await
        .expect("read the game")
        .expect("the game exists");
    let (first, second) = (object(FIRST_IMAGE), object(SECOND_IMAGE));
    assert_eq!(stored.game.images.carousel, [first, second, first]);
    assert_eq!(stored.game.images.library, [second]);
    let names: Vec<_> = stored.tags.iter().map(|tag| tag.name.as_str()).collect();
    assert_eq!(names, ["Arcade", "Co-op", "Zen"]);
    let developers: Vec<_> = stored
        .developers
        .iter()
        .map(|company| (company.name.as_str(), company.id.to_string()))
        .collect();
    assert_eq!(
        developers,
        [
            ("Alpha", "a0000000-0000-0000-0000-000000000002".to_owned()),
            ("Example", "a0000000-0000-0000-0000-000000000001".to_owned()),
            ("Example", "a0000000-0000-0000-0000-000000000003".to_owned()),
        ]
    );
    let logos: Vec<_> = stored
        .developers
        .iter()
        .map(|company| company.logo)
        .collect();
    assert_eq!(logos, [Some(first), None, None]);
    assert_eq!(stored.publishers.len(), 1);
    let ratings: Vec<_> = stored
        .age_ratings
        .iter()
        .map(|rating| {
            (
                rating.organization,
                rating.rating.as_str(),
                rating.cover_url.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        ratings,
        [
            (
                AgeRatingOrganization::Acb,
                "M",
                Some("https://example.test/m")
            ),
            (AgeRatingOrganization::Pegi, "18", None),
        ]
    );
    assert_eq!(stored.reviews.count, Some(2_147_483_657));
    let average = stored.reviews.average.expect("an average");
    assert!((average - 0.6).abs() < 1e-9);
    assert_eq!(stored.platforms, [1, 2, 3]);

    let details = test
        .db
        .version(version(VERSION), Archived::Hidden)
        .await
        .expect("read the version")
        .expect("the version exists");
    assert_eq!(details.dependencies, [version(SETUP_VERSION)]);
    let [linux, windows] = details.launch_options.as_slice() else {
        panic!("two launch options: {:?}", details.launch_options);
    };
    assert_eq!((linux.platform, linux.key.as_str()), (1, "Play"));
    assert_eq!(linux.command.args, ["first arg", "--second"]);
    let emulator = linux.emulator.as_ref().expect("an emulator reference");
    assert_eq!(emulator.game_id, game(EMULATOR));
    assert_eq!(emulator.version_id, version(EMULATOR_VERSION));
    assert_eq!(emulator.launch_key, "Run");
    assert_eq!(emulator.suggestions, ["Example suggestion"]);
    assert_eq!((windows.platform, windows.name.as_str()), (2, "Windows"));
    assert_eq!(windows.emulator, None);

    let details = test
        .db
        .version(version(EMULATOR_VERSION), Archived::Hidden)
        .await
        .expect("read the emulator version")
        .expect("the version exists");
    assert_eq!(
        details
            .launch_options
            .first()
            .map(|option| option.hints.clone()),
        Some(BTreeMap::from([
            ("umu.game_id".to_owned(), "example".to_owned()),
            ("umu.store".to_owned(), "example".to_owned()),
        ]))
    );

    let details = test
        .db
        .version(version(SETUP_VERSION), Archived::Hidden)
        .await
        .expect("read the setup version")
        .expect("the version exists");
    assert_eq!(details.version.kind, VersionKind::SetupOnly);
    let [prepare, after] = details.setup_steps.as_slice() else {
        panic!("two setup steps: {:?}", details.setup_steps);
    };
    assert_eq!((prepare.id.as_str(), prepare.idempotent), ("Prepare", true));
    assert_eq!((after.id.as_str(), after.platform), ("After", 3));
    assert_eq!(after.command.args, ["a b", ""]);
    assert_eq!(after.command.working_dir, "bin");
    assert_eq!(
        after.command.env,
        BTreeMap::from([
            ("A".to_owned(), String::new()),
            ("B".to_owned(), "2".to_owned()),
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn archived_records_stay_hidden_below_every_parent() {
    let test = with_relationships().await;
    let reader: &dyn LibraryReader = &test.db;
    for (table, record, source_hidden, game_hidden) in [
        ("versions", version_record(), false, false),
        ("games", game_record(), false, true),
        ("library_sources", source_record(), true, true),
    ] {
        assert_eq!(archive(&test, record).await, Change::Changed);
        let hidden = Archived::Hidden;
        let source_row = reader.library_source(source(SOURCE), hidden).await;
        assert_eq!(
            source_row.expect("read").is_none(),
            source_hidden,
            "{table}"
        );
        let game_row = reader
            .game(game(GAME), unrestricted(hidden))
            .await
            .expect("read");
        assert_eq!(game_row.is_none(), game_hidden, "{table}");
        if let Some(row) = game_row {
            assert_eq!(row.platforms, [1], "only the setup version still counts");
        }
        let list = reader
            .game_versions(game(GAME), hidden)
            .await
            .expect("read");
        assert_eq!(
            list.map(|list| list.iter().map(|row| row.id).collect::<Vec<_>>()),
            (!game_hidden).then(|| vec![version(SETUP_VERSION)]),
            "{table}"
        );
        assert_eq!(
            reader.version(version(VERSION), hidden).await,
            Ok(None),
            "{table}"
        );
        let sibling = reader.version(version(SETUP_VERSION), hidden).await;
        assert_eq!(sibling.expect("read").is_none(), game_hidden, "{table}");

        let included = Archived::Included;
        assert!(
            reader
                .library_source(source(SOURCE), included)
                .await
                .expect("read")
                .is_some()
        );
        let row = reader
            .game(game(GAME), unrestricted(included))
            .await
            .expect("read")
            .expect("a game");
        assert_eq!(row.game.archived_at.is_some(), table == "games");
        assert_eq!(row.game.source_archived, table == "library_sources");
        assert_eq!(row.platforms, [1, 2]);
        let row = reader
            .version(version(VERSION), included)
            .await
            .expect("read")
            .expect("a version");
        assert_eq!(row.version.archived_at.is_some(), table == "versions");
        assert_eq!(row.version.parent_archived, table != "versions");
        let list = reader
            .game_versions(game(GAME), included)
            .await
            .expect("read")
            .expect("a game");
        assert_eq!(list.len(), 2);

        assert_eq!(restore(&test, record).await, Change::Changed);
    }

    for archived in [Archived::Hidden, Archived::Included] {
        assert_eq!(
            reader.library_source(source(UNKNOWN), archived).await,
            Ok(None)
        );
        assert_eq!(
            reader.game(game(UNKNOWN), unrestricted(archived)).await,
            Ok(None)
        );
        assert_eq!(
            reader.game_versions(game(UNKNOWN), archived).await,
            Ok(None)
        );
        assert_eq!(reader.version(version(UNKNOWN), archived).await, Ok(None));
    }
    assert_eq!(reader.object_metadata(object(UNKNOWN)).await, Ok(None));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn numbers_keep_the_whole_unsigned_range() {
    let test = with_relationships().await;
    // The second object stores its numbers with decimal places that are all zero.
    run_model_fixture(
        &test,
        "INSERT INTO stored_objects (id, sha256, size, mime, purpose, visibility) VALUES \
            ('50000000-0000-0000-0000-0000000000f1', sha256('large'::bytea), \
                18446744073709551615, 'application/vnd.example', 'manifest', 'users'), \
            ('50000000-0000-0000-0000-0000000000f2', sha256('scale'::bytea), 5.00, \
                'image/png', 'game_image', 'public'); \
         UPDATE versions SET status = 'ready', manifest_object_id = '50000000-0000-0000-0000-0000000000f1', \
            manifest_id = sha256('manifest'::bytea), manifest_format = 3, \
            descriptor_revision = 18446744073709551615, manifest_size = 536870912, file_count = 0, \
            total_size = 18446744073709551615, chunk_count = 18446744073709551615 \
            WHERE id = '40000000-0000-0000-0000-000000000001'; \
         UPDATE games SET entry_version = 18446744073709551615 \
            WHERE id = '30000000-0000-0000-0000-000000000001'",
    )
    .await;
    let large = test
        .db
        .object_metadata(object("50000000-0000-0000-0000-0000000000f1"))
        .await
        .expect("read the object")
        .expect("the object exists");
    assert_eq!(large.size, u64::MAX);
    assert_eq!(large.media_type, "application/vnd.example");
    assert_eq!(large.purpose, ObjectPurpose::Manifest);
    assert_eq!(
        (large.visibility, large.owner),
        (ObjectVisibility::Users, None)
    );
    let scaled = test
        .db
        .object_metadata(object("50000000-0000-0000-0000-0000000000f2"))
        .await
        .expect("read the object")
        .expect("the object exists");
    assert_eq!(scaled.size, 5);
    let owned = test
        .db
        .object_metadata(object(SAVE_OBJECT))
        .await
        .expect("read the object")
        .expect("the object exists");
    assert_eq!(owned.visibility, ObjectVisibility::Owner);
    assert_eq!(
        owned.owner.map(|owner| owner.to_string()).as_deref(),
        Some("10000000-0000-0000-0000-000000000001")
    );

    let details = test
        .db
        .version(version(VERSION), Archived::Hidden)
        .await
        .expect("read the version")
        .expect("the version exists");
    let manifest = details.version.manifest.expect("a manifest");
    assert_eq!(manifest.object_id, large.id);
    assert_eq!((manifest.format, manifest.file_count), (3, 0));
    assert_eq!(manifest.manifest_size, 536_870_912);
    assert_eq!(
        [
            manifest.descriptor_revision,
            manifest.total_size,
            manifest.chunk_count
        ],
        [u64::MAX; 3]
    );

    // The last entry version is not followed by a wrapped one.
    let mut transaction = begin(&test).await;
    assert_eq!(
        transaction
            .update_game(game(GAME), &GameFields::named("Renamed"))
            .await,
        Err(StoreError::InvalidValue)
    );
    drop(transaction);
    let stored = test
        .db
        .game(game(GAME), unrestricted(Archived::Hidden))
        .await
        .expect("read the game")
        .expect("the game exists");
    assert_eq!(
        (stored.game.entry_version, stored.game.fields.name.as_str()),
        (u64::MAX, "Game")
    );
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn imported_records_keep_their_ids_and_times() {
    let test = TestDb::migrated().await;
    let mut import = test.db.begin_import().await.expect("begin an import");
    // One microsecond before the epoch, and a time that needs all its digits.
    let (created_at, updated_at) = (-1, 1_234_567_890_123_457);
    import
        .library_source(
            ImportedIdentity {
                id: source(SOURCE),
                created_at,
                updated_at,
            },
            &library(),
        )
        .await
        .expect("import a source");
    let mut record = new_game(source(SOURCE), "example");
    record.fields.released_at = Some(-2_208_988_800_000_000);
    import
        .game(
            ImportedIdentity {
                id: game(GAME),
                created_at,
                updated_at,
            },
            &record,
        )
        .await
        .expect("import a game");
    let imported_version = NewVersion {
        game_id: game(GAME),
        name: "First".into(),
        sort_key: "1".into(),
        kind: VersionKind::SetupOnly,
    };
    let identity = ImportedIdentity {
        id: version(VERSION),
        created_at,
        updated_at,
    };
    import
        .version(identity, &imported_version)
        .await
        .expect("import a version");
    import.commit().await.expect("commit the import");

    let stored = test
        .db
        .library_source(source(SOURCE), Archived::Hidden)
        .await
        .expect("read the source")
        .expect("the source keeps its id");
    assert_eq!(
        (stored.created_at, stored.updated_at),
        (created_at, updated_at)
    );
    let stored = test
        .db
        .game(game(GAME), unrestricted(Archived::Hidden))
        .await
        .expect("read the game")
        .expect("the game keeps its id");
    assert_eq!(
        (stored.game.created_at, stored.game.updated_at),
        (created_at, updated_at)
    );
    assert_eq!(stored.game.fields, record.fields);
    let stored = test
        .db
        .version(version(VERSION), Archived::Hidden)
        .await
        .expect("read the version")
        .expect("the version keeps its id");
    assert_eq!(
        (stored.version.created_at, stored.version.updated_at),
        (created_at, updated_at)
    );

    let mut repeated = test.db.begin_import().await.expect("begin a second import");
    assert_eq!(
        repeated.version(identity, &imported_version).await,
        Err(StoreError::Duplicate)
    );
    assert_eq!(repeated.commit().await, Err(StoreError::Failed));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn refused_and_abandoned_changes_leave_nothing_behind() {
    let test = with_relationships().await;
    let other = LibrarySourceFields {
        name: "Other".into(),
        root_path: "/other".into(),
    };
    let mut path = new_game(source(SOURCE), "game");
    for (relative_path, library_source, expected) in [
        ("game", SOURCE, StoreError::Duplicate),
        ("new", UNKNOWN, StoreError::MissingReference),
        ("../new", SOURCE, StoreError::InvalidValue),
        ("n\0w", SOURCE, StoreError::InvalidValue),
    ] {
        let mut transaction = begin(&test).await;
        transaction
            .create_library_source(&other)
            .await
            .expect("an earlier step succeeds");
        path.relative_path = relative_path.into();
        path.library_source_id = source(library_source);
        assert_eq!(transaction.create_game(&path).await, Err(expected));
        assert_eq!(
            transaction.create_library_source(&other).await,
            Err(StoreError::Failed),
            "no step follows a refused one"
        );
        assert_eq!(
            transaction.commit().await,
            Err(StoreError::Failed),
            "a commit must not report success for discarded changes"
        );
    }
    let mut abandoned = begin(&test).await;
    abandoned
        .create_library_source(&other)
        .await
        .expect("create a source");
    drop(abandoned);

    for (image, expected) in [
        (UNKNOWN, StoreError::MissingReference),
        (SAVE_OBJECT, StoreError::InvalidValue),
    ] {
        let mut transaction = begin(&test).await;
        let images = GameImages {
            banner: Some(object(FIRST_IMAGE)),
            library: vec![object(image)],
            ..GameImages::default()
        };
        assert_eq!(
            transaction.set_game_images(game(GAME), &images).await,
            Err(expected)
        );
        assert_eq!(transaction.commit().await, Err(StoreError::Failed));
    }
    assert_eq!(test.number("SELECT count(*) FROM library_sources").await, 1);
    assert_eq!(test.number("SELECT count(*) FROM games").await, 2);
    assert_eq!(test.number("SELECT count(*) FROM game_images").await, 4);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_connection_lost_at_commit_leaves_the_outcome_open() {
    let test = TestDb::migrated().await;
    let mut transaction = begin(&test).await;
    transaction
        .create_library_source(&library())
        .await
        .expect("create a source");
    assert_eq!(
        test.number(
            "SELECT count(pg_terminate_backend(pid, 5000)) FROM pg_stat_activity \
             WHERE datname = current_database() AND state = 'idle in transaction'"
        )
        .await,
        1
    );
    assert_eq!(transaction.commit().await, Err(StoreError::OutcomeUnknown));
    // Later work gets a new connection.
    let transaction = begin(&test).await;
    transaction.commit().await.expect("commit without changes");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn exclusive_write_access_waits_for_open_transactions() {
    let test = TestDb::migrated().await;
    let mut transaction = begin(&test).await;
    transaction
        .create_library_source(&library())
        .await
        .expect("create a source");
    let other_handle = test.db.clone();
    let mut exclusive = std::pin::pin!(other_handle.begin_exclusive_write());
    assert!(
        tokio::time::timeout(Duration::from_millis(200), exclusive.as_mut())
            .await
            .is_err()
    );
    transaction.commit().await.expect("commit");
    let exclusive = exclusive.await.expect("the writer has finished");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), test.db.begin_write())
            .await
            .is_err(),
        "no writer starts during exclusive access"
    );
    exclusive.commit().await.expect("end exclusive access");
    begin(&test).await.commit().await.expect("writers continue");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_commit_that_nobody_waits_for_still_finishes() {
    let test = TestDb::migrated().await;
    let mut transaction = begin(&test).await;
    transaction
        .create_library_source(&library())
        .await
        .expect("create a source");
    let mut commit = transaction.commit();
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(commit.as_mut().poll(&mut context).is_pending());
    drop(commit);
    // Exclusive access starts only after the commit has been answered.
    let exclusive = tokio::time::timeout(Duration::from_secs(10), test.db.begin_exclusive_write())
        .await
        .expect("the commit gives its access back")
        .expect("a transaction");
    assert_eq!(test.number("SELECT count(*) FROM library_sources").await, 1);
    exclusive.commit().await.expect("end exclusive access");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_later_of_two_writers_records_the_later_time() {
    let test = with_relationships().await;
    // This transaction starts first and changes the game last.
    let mut early = begin(&test).await;
    let mut late = begin(&test).await;
    late.update_game(game(GAME), &GameFields::named("First"))
        .await
        .expect("the first change");
    late.commit().await.expect("commit the first change");
    let read = || test.db.game(game(GAME), unrestricted(Archived::Hidden));
    let first = read().await.expect("read").expect("a game");
    early
        .update_game(game(GAME), &GameFields::named("Second"))
        .await
        .expect("the second change");
    early.commit().await.expect("commit the second change");
    let second = read().await.expect("read").expect("a game");
    assert_eq!(second.game.fields.name, "Second");
    assert_eq!(second.game.entry_version, first.game.entry_version + 1);
    assert!(second.game.updated_at > first.game.updated_at);
}
