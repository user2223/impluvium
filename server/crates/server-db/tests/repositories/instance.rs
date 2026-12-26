// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The name and the logo of the server.

use server_db::FileObjectStore;
use server_db::domain::ports::instance::{Appearance, InstanceSettings, InstanceStore};
use server_db::domain::ports::objects::{CleanupLimit, NewObject, ObjectCleanup, ObjectStore};

use super::objects::DataDir;
use super::*;

pub(super) async fn add(
    test: &TestDb,
    store: &FileObjectStore,
    purpose: ObjectPurpose,
) -> ObjectId {
    let object = NewObject {
        purpose,
        visibility: ObjectVisibility::Public,
        owner: None,
    };
    let mut upload = store.upload(object).await.expect("start an upload");
    let picture = b"\x89PNG\r\n\x1a\n and more".to_vec();
    upload.write(picture).await.expect("write the picture");
    let staged = upload.finish().await.expect("a staged object");
    let mut transaction = begin(test).await;
    let id = transaction.add_object(staged).await.expect("a record");
    transaction.commit().await.expect("commit");
    id
}

fn named(name: &str, logo: Option<ObjectId>) -> Appearance {
    Appearance {
        name: name.into(),
        logo,
    }
}

async fn settings(test: &TestDb) -> InstanceSettings {
    test.db.settings().await.expect("the settings")
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn the_name_and_the_logo_change_together() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let fresh = settings(&test).await;
    assert_eq!((fresh.name.as_str(), fresh.logo), ("impluvium", None));
    assert!(fresh.show_game_panel_text_decoration);

    let logo = add(&test, &store, ObjectPurpose::ServerLogo).await;
    let set = test.db.set_appearance(&named("Cellar", Some(logo))).await;
    assert_eq!(set, Ok(true));
    let changed = settings(&test).await;
    assert_eq!(
        (changed.name.as_str(), changed.logo),
        ("Cellar", Some(logo))
    );
    assert!(changed.show_game_panel_text_decoration);

    // A picture for something else, and none at all.
    let other = add(&test, &store, ObjectPurpose::ArticleImage).await;
    for unusable in [other, object(UNKNOWN)] {
        let set = test
            .db
            .set_appearance(&named("Attic", Some(unusable)))
            .await;
        assert_eq!(set, Ok(false));
        assert_eq!(settings(&test).await, changed);
    }

    // The logo stays for as long as the server shows it.
    test.run(&format!(
        "UPDATE stored_objects SET created_at = now() - interval '8 days'
        WHERE id IN ('{logo}', '{other}')"
    ))
    .await;
    let respect = CleanupLimit::Respect;
    let report = store.clean_up(respect).await.expect("a cleanup");
    assert_eq!(report.trashed, 1, "only the unused picture");
    assert!(matches!(store.open(logo).await, Ok(Some(_))));

    assert_eq!(
        test.db.set_appearance(&named("Cellar", None)).await,
        Ok(true)
    );
    assert_eq!(settings(&test).await.logo, None);
    assert!(
        matches!(store.open(logo).await, Ok(Some(_))),
        "until the cleanup"
    );
    let report = store.clean_up(respect).await.expect("a cleanup");
    assert_eq!(report.trashed, 1);
    assert!(matches!(store.open(logo).await, Ok(None)));
}
