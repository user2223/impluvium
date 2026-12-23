// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Stored objects: their files and records belong together.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use server_db::FileObjectStore;
use server_db::domain::object::ObjectFormat;
use server_db::domain::ports::objects::{NewObject, ObjectError, ObjectStore, StagedObject};

use super::*;

/// A data directory as the start prepares it, removed at the end.
pub(super) struct DataDir(pub(super) PathBuf);

impl DataDir {
    pub(super) fn new() -> Self {
        let name = format!("impluvium_objects_{}", unique_suffix());
        let path = std::env::temp_dir().join(name);
        for shard in 0..=u8::MAX {
            fs::create_dir_all(path.join(format!("objects/{shard:02x}"))).expect("a shard");
        }
        fs::create_dir(path.join("trash")).expect("the trash");
        Self(path)
    }

    pub(super) fn files(&self) -> Vec<PathBuf> {
        let list = |path: &Path| {
            let entries = fs::read_dir(path).expect("list a directory");
            entries
                .map(|entry| entry.expect("an entry").path())
                .collect::<Vec<_>>()
        };
        let mut shards = list(&self.0.join("objects"));
        shards.retain(|shard| shard.is_dir());
        shards.iter().flat_map(|shard| list(shard)).collect()
    }
}

impl Drop for DataDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let number = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{}_{number}", std::process::id())
}

/// A picture of more than one part.
fn picture() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend((0..200_000_u32).map(|number| number.to_le_bytes()[0]));
    bytes
}

pub(super) async fn stage(store: &dyn ObjectStore) -> StagedObject {
    let object = NewObject {
        purpose: ObjectPurpose::GameImage,
        visibility: ObjectVisibility::Public,
        owner: None,
    };
    let mut upload = store.upload(object).await.expect("start an upload");
    for part in picture().chunks(70_000) {
        upload.write(part.to_vec()).await.expect("write a part");
    }
    upload.finish().await.expect("a staged object")
}

pub(super) fn icon(id: ObjectId) -> GameImages {
    GameImages {
        icon: Some(id),
        ..GameImages::default()
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn an_object_is_recorded_with_its_use_and_read_back() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let staged = stage(&store).await;
    let id = staged.id();
    assert!(matches!(store.open(id).await, Ok(None)), "not recorded yet");

    let mut transaction = begin(&test).await;
    assert_eq!(transaction.add_object(staged).await, Ok(id));
    let change = transaction.set_game_images(game(GAME), &icon(id)).await;
    assert_eq!(change, Ok(Change::Changed));
    transaction.commit().await.expect("commit");

    let name = id.to_string();
    let path = data.0.join("objects").join(&name[..2]).join(&name);
    assert_eq!(data.files(), [path.as_path()]);
    let mode = fs::metadata(&path).expect("the file").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut content = store.open(id).await.expect("open").expect("the object");
    let metadata = content.metadata().clone();
    assert_eq!(metadata.media_type, ObjectFormat::Png.media_type());
    assert_eq!(metadata.purpose, ObjectPurpose::GameImage);
    assert_eq!(metadata.size, picture().len() as u64);
    // A file that is open can still be read when the cleanup removes it.
    fs::remove_file(&path).expect("remove the file");
    let mut bytes = Vec::new();
    while let Some(part) = content.next().await.expect("read a part") {
        bytes.extend(part);
    }
    assert!(bytes == picture());
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn only_an_unclear_commit_keeps_the_file_of_an_unrecorded_object() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    drop(stage(&store).await);
    assert_eq!(data.files().len(), 0, "never recorded");

    let mut abandoned = begin(&test).await;
    abandoned
        .add_object(stage(&store).await)
        .await
        .expect("record");
    assert_eq!(data.files().len(), 1);
    drop(abandoned);
    assert_eq!(data.files().len(), 0, "abandoned");

    let mut refused = begin(&test).await;
    refused
        .add_object(stage(&store).await)
        .await
        .expect("record");
    let result = refused
        .set_game_images(game(GAME), &icon(object(UNKNOWN)))
        .await;
    assert_eq!(result, Err(StoreError::MissingReference));
    assert_eq!(refused.commit().await, Err(StoreError::Failed));
    assert_eq!(data.files().len(), 0, "refused");

    let mut unclear = begin(&test).await;
    unclear
        .add_object(stage(&store).await)
        .await
        .expect("record");
    test.number(
        "SELECT count(pg_terminate_backend(pid, 5000)) FROM pg_stat_activity \
         WHERE datname = current_database() AND state = 'idle in transaction'",
    )
    .await;
    assert_eq!(unclear.commit().await, Err(StoreError::OutcomeUnknown));
    assert_eq!(data.files().len(), 1, "it might have been recorded");
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires PostgreSQL (IMPLUVIUM_TEST_DATABASE_URL)"]
async fn a_file_that_does_not_match_its_record_is_never_handed_out() {
    let test = with_relationships().await;
    let data = DataDir::new();
    let store = FileObjectStore::new(test.db.clone(), &data.0);
    let mut transaction = begin(&test).await;
    let staged = stage(&store).await;
    let id = transaction.add_object(staged).await.expect("record");
    transaction.commit().await.expect("commit");
    let path = data.files().remove(0);
    let elsewhere = data.0.join("elsewhere");

    fs::write(&path, &picture()[1..]).expect("shorten the file");
    assert_eq!(store.open(id).await.err(), Some(ObjectError::Storage));
    fs::write(&elsewhere, picture()).expect("another file");
    fs::remove_file(&path).expect("remove the file");
    assert_eq!(store.open(id).await.err(), Some(ObjectError::Storage));
    symlink(&elsewhere, &path).expect("a link in its place");
    assert_eq!(store.open(id).await.err(), Some(ObjectError::Storage));

    fs::remove_file(&path).expect("remove the link");
    test.run(&format!("DELETE FROM stored_objects WHERE id = '{id}'"))
        .await;
    assert!(matches!(store.open(id).await, Ok(None)));
}
