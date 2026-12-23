// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The cleanup of unused objects.
//!
//! It only ever moves forward. One transaction replaces the records of unused
//! objects with entries in `trashed_objects`; the files follow, and each run
//! first completes what the entries say is left to do. There is no state that
//! would need to be undone.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use server_domain::credential::BoxFuture;
use server_domain::ports::objects::{
    CleanupLimit, CleanupReport, Listing, ObjectCleanup, ObjectError,
};
use server_domain::record_id::ObjectId;

use super::{FileObjectStore, OBJECTS_DIR, TRASH_DIR, blocking, file_name};
use crate::backup::files::sync_dir;

/// A younger file without a record may belong to an upload under way.
const UNKNOWN_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The places an object's file can be.
struct Places {
    objects: PathBuf,
    trash: PathBuf,
}

impl Places {
    fn active(&self, id: ObjectId) -> PathBuf {
        self.objects.join(file_name(id))
    }

    fn trashed(&self, id: ObjectId) -> PathBuf {
        self.trash.join(id.to_string())
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Moves the files that are not in the trash yet. A file that is in neither
/// place stops nothing.
fn move_to_trash(places: &Places, ids: &[ObjectId]) -> io::Result<()> {
    let mut left = BTreeSet::new();
    for id in ids {
        let (from, to) = (places.active(*id), places.trashed(*id));
        if !exists(&from)? {
            continue;
        }
        // Ids are never used twice, so nothing can be there already.
        if exists(&to)? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(&from, &to)?;
        left.extend(from.parent().map(Path::to_owned));
    }
    if !left.is_empty() {
        sync_dir(&places.trash)?;
    }
    left.iter().try_for_each(|directory| sync_dir(directory))
}

/// Removes files for good. Afterwards their entries may be deleted, so nothing
/// of an earlier move may be left that is not durable.
fn remove_from_trash(places: &Places, ids: &[ObjectId]) -> io::Result<()> {
    let mut touched = BTreeSet::new();
    for id in ids {
        match fs::remove_file(places.trashed(*id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        touched.insert(places.trash.clone());
        touched.extend(places.active(*id).parent().map(Path::to_owned));
    }
    touched.iter().try_for_each(|directory| sync_dir(directory))
}

fn names(directory: &Path) -> io::Result<Vec<String>> {
    fs::read_dir(directory)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// Compares the files with the records. It changes nothing.
fn compare(
    places: &Places,
    stored: &HashSet<String>,
    trashed: &HashSet<String>,
) -> io::Result<(Listing, Listing)> {
    let mut unknown = Listing::default();
    let mut found = HashSet::new();
    let mut check = |directory: &Path, name: String, known: bool| -> io::Result<()> {
        if !known {
            let modified = match fs::symlink_metadata(directory.join(&name)) {
                Ok(metadata) => metadata.modified()?,
                // An upload was given up in the meantime.
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            };
            let age = SystemTime::now().duration_since(modified);
            if age.is_ok_and(|age| age > UNKNOWN_AFTER) {
                unknown.add(&name);
            }
        }
        found.insert(name);
        Ok(())
    };
    for shard in names(&places.objects)? {
        let directory = places.objects.join(&shard);
        if shard.len() != 2 || !directory.is_dir() {
            check(&places.objects, shard, false)?;
            continue;
        }
        for name in names(&directory)? {
            let known = stored.contains(&name) || trashed.contains(&name);
            check(&directory, name, known)?;
        }
    }
    for name in names(&places.trash)? {
        let known = trashed.contains(&name);
        check(&places.trash, name, known)?;
    }
    let mut missing: Vec<&String> = stored.union(trashed).collect();
    missing.retain(|id| !found.contains(*id));
    missing.sort_unstable();
    let mut lost = Listing::default();
    for id in missing {
        lost.add(id);
    }
    Ok((lost, unknown))
}

async fn files<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, ObjectError> {
    blocking(move || work().map_err(|_| ObjectError::Storage)).await
}

impl FileObjectStore {
    fn places(&self) -> Places {
        Places {
            objects: self.data.join(OBJECTS_DIR),
            trash: self.data.join(TRASH_DIR),
        }
    }

    /// Moves every file that belongs in the trash and is not there yet.
    async fn move_trashed(&self) -> Result<(), ObjectError> {
        let entries = self.db.trashed_objects().await?;
        let ids: Vec<ObjectId> = entries.iter().map(|entry| entry.id).collect();
        let places = self.places();
        files(move || move_to_trash(&places, &ids)).await
    }

    /// Removes the files whose time in the trash is over, then their entries.
    async fn remove_expired(&self) -> Result<u64, ObjectError> {
        let mut entries = self.db.trashed_objects().await?;
        entries.retain(|entry| entry.expired);
        let ids: Vec<ObjectId> = entries.iter().map(|entry| entry.id).collect();
        let places = self.places();
        let ids = files(move || remove_from_trash(&places, &ids).map(|()| ids)).await?;
        Ok(self.db.forget_trashed(&ids).await?)
    }

    async fn run_cleanup(&self, limit: CleanupLimit) -> Result<CleanupReport, ObjectError> {
        let _one_at_a_time = self.cleanup.lock().await;
        self.move_trashed().await?;
        let removed = self.remove_expired().await?;
        // After an unclear commit the run ends here. The next one finds in the
        // database whether there is anything to move.
        let outcome = self.db.trash_unused_objects(limit).await?;
        if outcome.trashed > 0 {
            self.move_trashed().await?;
        }
        let (stored, trashed) = self.db.object_names().await?;
        let places = self.places();
        let (lost, unknown) = files(move || compare(&places, &stored, &trashed)).await?;
        Ok(CleanupReport {
            removed,
            trashed: outcome.trashed,
            held_back: outcome.held_back,
            lost,
            unknown,
        })
    }
}

impl ObjectCleanup for FileObjectStore {
    fn clean_up(&self, limit: CleanupLimit) -> BoxFuture<'_, Result<CleanupReport, ObjectError>> {
        // A run that has begun goes on when nobody waits for it any more.
        // Otherwise the next one could start while its last step still runs.
        let store = self.clone();
        Box::pin(async move {
            tokio::spawn(async move { store.run_cleanup(limit).await })
                .await
                .unwrap_or(Err(ObjectError::Storage))
        })
    }
}
