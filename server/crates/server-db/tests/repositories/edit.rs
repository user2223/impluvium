// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Changing a part of a game, as an administrator does.

use server_db::FileObjectStore;
use server_db::domain::ports::catalog::Viewer;
use server_db::domain::ports::library::{Game, GamePatch};
use server_db::domain::ports::objects::{CleanupLimit, ObjectCleanup, ObjectStore};
use server_db::domain::principal::Role;
use server_db::domain::record_id::UserId;

use super::objects::{DataDir, stage};
use super::*;

/// 2004-11-16.
const RELEASED: i64 = 1_100_563_200_000_000;

async fn stored(test: &TestDb) -> Game {
    let game = test.db.game(game(GAME), unrestricted(Archived::Included));
    let details = game.await.expect("read the game");
    details.expect("the game exists").game
}

async fn patch(test: &TestDb, patch: &GamePatch) -> Result<Change, StoreError> {
    let mut transaction = begin(test).await;
    let change = transaction.patch_game(game(GAME), patch).await?;
    transaction.commit().await.expect("commit");
    Ok(change)
}

/// A game with every field and picture, also those that nobody edits.
async fn with_everything() -> TestDb {
    let test = with_relationships().await;
    let fields = GameFields {
        short_description: "Short".into(),
        description: "Long".into(),
        released_at: Some(RELEASED),
        metadata: Some(MetadataReference {
            source: "Steam".into(),
            id: "70".into(),
        }),
        featured: true,
        ..GameFields::named("Game")
    };
    let images = GameImages {
        icon: Some(object(FIRST_IMAGE)),
        banner: Some(object(FIRST_IMAGE)),
        cover: Some(object(SECOND_IMAGE)),
        carousel: vec![object(SECOND_IMAGE), object(FIRST_IMAGE)],
        library: vec![object(FIRST_IMAGE), object(SECOND_IMAGE)],
    };
    let mut transaction = begin(&test).await;
    let id = game(GAME);
    transaction.update_game(id, &fields).await.expect("fields");
    transaction
        .set_game_images(id, &images)
        .await
        .expect("images");
    transaction.commit().await.expect("commit");
    test
}

/// What a patch does to a game in memory.
fn patched(mut game: Game, patch: &GamePatch) -> Game {
    let GamePatch {
        name,
        short_description,
        description,
        released_at,
        featured,
        cover,
        banner,
        carousel,
    } = patch.clone();
    let (fields, images) = (&mut game.fields, &mut game.images);
    fields.name = name.unwrap_or(fields.name.clone());
    fields.short_description = short_description.unwrap_or(fields.short_description.clone());
    fields.description = description.unwrap_or(fields.description.clone());
    fields.released_at = released_at.unwrap_or(fields.released_at);
    fields.featured = featured.unwrap_or(fields.featured);
    images.cover = cover.unwrap_or(images.cover);
    images.banner = banner.unwrap_or(images.banner);
    images.carousel = carousel.unwrap_or(images.carousel.clone());
    game
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_patch_changes_only_what_it_names() {
    let test = with_everything().await;
    let nothing = GamePatch::default;
    let (first, second) = (object(FIRST_IMAGE), object(SECOND_IMAGE));
    for (what, change) in [
        (
            "name",
            GamePatch {
                name: Some("Renamed".into()),
                ..nothing()
            },
        ),
        (
            "short",
            GamePatch {
                short_description: Some("Line".into()),
                ..nothing()
            },
        ),
        (
            "no short",
            GamePatch {
                short_description: Some(String::new()),
                ..nothing()
            },
        ),
        (
            "text",
            GamePatch {
                description: Some("# Text".into()),
                ..nothing()
            },
        ),
        (
            "no text",
            GamePatch {
                description: Some(String::new()),
                ..nothing()
            },
        ),
        (
            "day",
            GamePatch {
                released_at: Some(Some(-86_400_000_000)),
                ..nothing()
            },
        ),
        (
            "no day",
            GamePatch {
                released_at: Some(None),
                ..nothing()
            },
        ),
        (
            "not featured",
            GamePatch {
                featured: Some(false),
                ..nothing()
            },
        ),
        (
            "cover",
            GamePatch {
                cover: Some(Some(first)),
                ..nothing()
            },
        ),
        (
            "no cover",
            GamePatch {
                cover: Some(None),
                ..nothing()
            },
        ),
        (
            "banner",
            GamePatch {
                banner: Some(Some(second)),
                ..nothing()
            },
        ),
        (
            "no banner",
            GamePatch {
                banner: Some(None),
                ..nothing()
            },
        ),
        (
            "order",
            GamePatch {
                carousel: Some(vec![first, second, first]),
                ..nothing()
            },
        ),
        (
            "no pictures",
            GamePatch {
                carousel: Some(Vec::new()),
                ..nothing()
            },
        ),
        (
            "all",
            GamePatch {
                name: Some("All".into()),
                short_description: Some("Line".into()),
                description: Some("Text".into()),
                released_at: Some(Some(RELEASED)),
                featured: Some(true),
                cover: Some(Some(second)),
                banner: Some(Some(first)),
                carousel: Some(vec![second]),
            },
        ),
    ] {
        let before = stored(&test).await;
        assert_eq!(patch(&test, &change).await, Ok(Change::Changed), "{what}");
        let after = stored(&test).await;
        assert_eq!(after.entry_version, before.entry_version + 1, "{what}");
        assert!(after.updated_at > before.updated_at, "{what}");
        let expected = Game {
            entry_version: after.entry_version,
            updated_at: after.updated_at,
            ..patched(before, &change)
        };
        assert_eq!(after, expected, "{what}");
        for again in [&change, &nothing()] {
            assert_eq!(patch(&test, again).await, Ok(Change::Unchanged), "{what}");
        }
        assert_eq!(stored(&test).await, after, "{what}");
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_refused_patch_changes_nothing() {
    let test = with_everything().await;
    let before = stored(&test).await;
    let named = || GamePatch {
        name: Some("Renamed".into()),
        ..GamePatch::default()
    };
    for (image, error) in [
        (object(UNKNOWN), StoreError::MissingReference),
        (object(SAVE_OBJECT), StoreError::InvalidValue),
    ] {
        for refused in [
            GamePatch {
                cover: Some(Some(image)),
                ..named()
            },
            GamePatch {
                banner: Some(Some(image)),
                ..named()
            },
            GamePatch {
                carousel: Some(vec![object(FIRST_IMAGE), image]),
                ..named()
            },
        ] {
            assert_eq!(patch(&test, &refused).await, Err(error), "{refused:?}");
        }
    }
    let unusable = GamePatch {
        description: Some("a\0b".into()),
        ..named()
    };
    assert_eq!(patch(&test, &unusable).await, Err(StoreError::InvalidValue));
    assert_eq!(stored(&test).await, before);

    let mut transaction = begin(&test).await;
    let unknown = transaction.patch_game(game(UNKNOWN), &named()).await;
    assert_eq!(unknown, Ok(Change::NotFound));
    drop(transaction);
    for record in [game_record(), source_record()] {
        archive(&test, record).await;
        let before = stored(&test).await;
        assert_eq!(
            patch(&test, &named()).await,
            Ok(Change::NotFound),
            "{record:?}"
        );
        assert_eq!(stored(&test).await, before, "{record:?}");
        restore(&test, record).await;
    }
    assert_eq!(patch(&test, &named()).await, Ok(Change::Changed));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn two_patches_at_once_keep_both_changes() {
    let test = with_everything().await;
    let name = GamePatch {
        name: Some("Renamed".into()),
        ..GamePatch::default()
    };
    let text = GamePatch {
        description: Some("Text".into()),
        carousel: Some(vec![object(FIRST_IMAGE)]),
        ..GamePatch::default()
    };
    let mut first = begin(&test).await;
    let mut second = begin(&test).await;
    let id = game(GAME);
    assert_eq!(first.patch_game(id, &name).await, Ok(Change::Changed));
    let waiting = async {
        let change = second.patch_game(id, &text).await;
        second.commit().await.expect("commit the second change");
        change
    };
    let committing = async {
        // The second one waits for the first by now.
        tokio::time::sleep(Duration::from_millis(200)).await;
        first.commit().await.expect("commit the first change");
    };
    let (change, ()) = tokio::join!(waiting, committing);
    assert_eq!(change, Ok(Change::Changed));
    let game = stored(&test).await;
    assert_eq!(game.fields.name, "Renamed");
    assert_eq!(game.fields.description, "Text");
    assert_eq!(game.images.carousel, [object(FIRST_IMAGE)]);
}

/// The picture is found with every use, and only as long as somebody may see
/// one of its games.
#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_picture_follows_the_games_that_have_it() {
    let test = with_relationships().await;
    let store = FileObjectStore::new(test.db.clone(), std::path::Path::new("unused"));
    let user = UserId::parse("10000000-0000-0000-0000-000000000001").expect("a user id");
    let viewer = Some(Viewer::new(user, Role::User));
    let picture = object(SECOND_IMAGE);
    let set = async |id: &str, images: GameImages| {
        let mut transaction = begin(&test).await;
        let change = transaction.set_game_images(game(id), &images).await;
        change.expect("the images");
        transaction.commit().await.expect("commit");
    };
    let seen = async |viewer| {
        let found = store.find(picture, viewer).await.expect("an answer");
        found.expect("the picture").in_visible_game
    };
    let unused = GameImages::default;
    set(GAME, unused()).await;
    assert!(!seen(viewer).await, "nobody uses it");
    for images in [
        GameImages {
            cover: Some(picture),
            ..unused()
        },
        GameImages {
            banner: Some(picture),
            ..unused()
        },
        GameImages {
            icon: Some(picture),
            ..unused()
        },
        GameImages {
            carousel: vec![picture],
            ..unused()
        },
        GameImages {
            library: vec![picture],
            ..unused()
        },
    ] {
        set(GAME, images.clone()).await;
        assert!(seen(viewer).await, "{images:?}");
        assert!(!seen(None).await, "{images:?}");
    }
    // Two games have it. It is there until both are gone.
    let cover = GameImages {
        cover: Some(picture),
        ..unused()
    };
    set(EMULATOR, cover).await;
    archive(&test, game_record()).await;
    assert!(seen(viewer).await);
    archive(&test, ArchivableRecord::Game(game(EMULATOR))).await;
    assert!(!seen(viewer).await);
    restore(&test, game_record()).await;
    assert!(seen(viewer).await);
    archive(&test, source_record()).await;
    assert!(!seen(viewer).await);

    let save = store
        .find(object(SAVE_OBJECT), viewer)
        .await
        .expect("an answer");
    assert!(!save.expect("the save").in_visible_game);
    assert_eq!(store.find(object(UNKNOWN), viewer).await, Ok(None));
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_replaced_picture_goes_and_one_in_use_stays() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let mut pictures = Vec::new();
    for _ in 0..3 {
        let staged = stage(&store).await;
        let mut transaction = begin(&test).await;
        pictures.push(transaction.add_object(staged).await.expect("record it"));
        transaction.commit().await.expect("commit");
    }
    let [old, new, image] = pictures[..] else {
        panic!("three pictures")
    };
    let cover = |cover| GamePatch {
        cover: Some(Some(cover)),
        carousel: Some(vec![image]),
        ..GamePatch::default()
    };
    assert_eq!(patch(&test, &cover(old)).await, Ok(Change::Changed));
    assert_eq!(patch(&test, &cover(new)).await, Ok(Change::Changed));
    archive(&test, game_record()).await;
    test.run("UPDATE stored_objects SET created_at = now() - interval '8 days'")
        .await;
    store
        .clean_up(CleanupLimit::Ignore)
        .await
        .expect("clean up");
    for (picture, stays) in [(old, false), (new, true), (image, true)] {
        let found = store.find(picture, None).await.expect("an answer");
        assert_eq!(found.is_some(), stays);
        let content = store.open(picture).await.expect("open");
        assert_eq!(content.is_some(), stays);
    }
}
