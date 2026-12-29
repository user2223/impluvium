// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The files of stored objects, below `objects` in the data directory.
//!
//! A file is written under its final name, which only the server chooses.
//! It counts for nothing until its record is committed, and that happens only
//! after the file and its directory entry are durable. So a committed record
//! always has its complete file, and a crash can only leave a file without a
//! record. Files never change afterwards, which is why readers need no lock.

mod cleanup;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::object::ObjectFormat;
use server_domain::ports::StoreError;
use server_domain::ports::catalog::Viewer;
use server_domain::ports::library::{LibraryReader, ObjectMetadata};
use server_domain::ports::objects::{
    FoundObject, NewObject, ObjectContent, ObjectError, ObjectStore, ObjectUpload, StagedObject,
};
use server_domain::record_id::ObjectId;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::backup::files::{create_new_private, create_private_dir, sync_dir};
use crate::pool::Database;
use crate::repositories::objects::find;

/// The directory of the objects in the data directory.
pub(crate) const OBJECTS_DIR: &str = "objects";
/// The directory for the files of unused objects until their final removal.
pub(crate) const TRASH_DIR: &str = "trash";

/// The number of bytes handed out at a time.
const PART_BYTES: usize = 64 * 1024;

/// Creates a root directory of the data directory unless it exists, and makes
/// it durable. For the objects this includes every directory a file can go to:
/// an upload then never depends on a directory that is not durable yet.
pub(crate) fn prepare_root(data: &Path, name: &str) -> io::Result<()> {
    let create = |path: &Path| match create_private_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // The type of the entry itself: a link does not count.
            if fs::symlink_metadata(path)?.is_dir() {
                Ok(())
            } else {
                Err(io::ErrorKind::NotADirectory.into())
            }
        }
        other => other,
    };
    let root = data.join(name);
    create(&root)?;
    if name == OBJECTS_DIR {
        for shard in 0..=u8::MAX {
            create(&root.join(format!("{shard:02x}")))?;
        }
        sync_dir(&root)?;
    }
    sync_dir(data)
}

/// The file system steps of an upload. Tests record them and let them fail.
trait Files: Send + Sync + 'static {
    type File: Send + 'static;
    fn create(&self, path: &Path) -> io::Result<Self::File>;
    fn write(&self, file: &mut Self::File, bytes: &[u8]) -> io::Result<()>;
    fn sync(&self, file: &Self::File) -> io::Result<()>;
    fn sync_dir(&self, path: &Path) -> io::Result<()>;
    fn remove(&self, path: &Path) -> io::Result<()>;
}

struct RealFiles;

impl Files for RealFiles {
    type File = File;

    fn create(&self, path: &Path) -> io::Result<File> {
        create_new_private(path)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }

    fn sync(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        sync_dir(path)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

/// Removes a file that no record refers to. A file that cannot be removed
/// stays without a record, which is harmless.
struct Unrecorded<F: Files> {
    files: Arc<F>,
    path: PathBuf,
}

impl<F: Files> Unrecorded<F> {
    fn remove(&self) {
        let _ = self.files.remove(&self.path);
    }
}

/// Writes one file. All steps block. Dropping it removes the file, unless the
/// staged object has taken over.
struct FileWriter<F: Files> {
    id: ObjectId,
    object: NewObject,
    file: F::File,
    hash: Sha256,
    size: u64,
    start: Vec<u8>,
    unrecorded: Option<Unrecorded<F>>,
}

impl<F: Files> Drop for FileWriter<F> {
    fn drop(&mut self) {
        if let Some(unrecorded) = self.unrecorded.take() {
            unrecorded.remove();
        }
    }
}

impl<F: Files> FileWriter<F> {
    fn create(
        files: Arc<F>,
        path: PathBuf,
        id: ObjectId,
        object: NewObject,
    ) -> Result<Self, ObjectError> {
        // An existing file is never opened and never removed.
        let file = files.create(&path).map_err(|_| ObjectError::Storage)?;
        Ok(Self {
            id,
            object,
            file,
            hash: Sha256::new(),
            size: 0,
            start: Vec::new(),
            unrecorded: Some(Unrecorded { files, path }),
        })
    }

    fn format(&self) -> Result<ObjectFormat, ObjectError> {
        let format = self.object.purpose.format_of(&self.start);
        format.ok_or(ObjectError::UnsupportedFormat)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), ObjectError> {
        let added = u64::try_from(bytes.len()).map_err(|_| ObjectError::TooLarge)?;
        let size = self.size.checked_add(added).ok_or(ObjectError::TooLarge)?;
        if size > self.object.purpose.max_bytes() {
            return Err(ObjectError::TooLarge);
        }
        let missing = ObjectFormat::SIGNATURE_BYTES - self.start.len();
        if missing > 0 {
            self.start
                .extend_from_slice(&bytes[..missing.min(bytes.len())]);
            if self.start.len() == ObjectFormat::SIGNATURE_BYTES {
                self.format()?;
            }
        }
        let unrecorded = self.unrecorded.as_ref().ok_or(ObjectError::Storage)?;
        unrecorded
            .files
            .write(&mut self.file, bytes)
            .map_err(|_| ObjectError::Storage)?;
        self.hash.update(bytes);
        self.size = size;
        Ok(())
    }

    fn finish(mut self) -> Result<StagedObject, ObjectError> {
        if self.size == 0 {
            return Err(ObjectError::Empty);
        }
        let format = self.format()?;
        let unrecorded = self.unrecorded.as_ref().ok_or(ObjectError::Storage)?;
        let shard = unrecorded.path.parent().ok_or(ObjectError::Storage)?;
        unrecorded
            .files
            .sync(&self.file)
            .and_then(|()| unrecorded.files.sync_dir(shard))
            .map_err(|_| ObjectError::Storage)?;
        let unrecorded = self.unrecorded.take().ok_or(ObjectError::Storage)?;
        Ok(StagedObject::new(
            self.id,
            self.object,
            format,
            self.hash.clone().finalize().into(),
            self.size,
            Box::new(move || unrecorded.remove()),
        ))
    }
}

/// Runs blocking file work on a thread meant for it.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ObjectError> + Send + 'static,
) -> Result<T, ObjectError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(ObjectError::Storage))
}

/// Taken out while a step runs on another thread. It does not come back after
/// an error or when the caller stops waiting, and its file is removed then.
struct Upload(Option<FileWriter<RealFiles>>);

impl ObjectUpload for Upload {
    fn write(&mut self, bytes: Vec<u8>) -> BoxFuture<'_, Result<(), ObjectError>> {
        Box::pin(async move {
            let mut writer = self.0.take().ok_or(ObjectError::Storage)?;
            self.0 = Some(
                blocking(move || {
                    writer.write(&bytes)?;
                    Ok(writer)
                })
                .await?,
            );
            Ok(())
        })
    }

    fn finish(mut self: Box<Self>) -> BoxFuture<'static, Result<StagedObject, ObjectError>> {
        Box::pin(async move {
            let writer = self.0.take().ok_or(ObjectError::Storage)?;
            blocking(move || writer.finish()).await
        })
    }
}

struct Content {
    metadata: ObjectMetadata,
    /// Taken out while a part is read. After an error, or when the caller
    /// stops waiting, it does not come back and reading fails from then on.
    file: Option<File>,
    ended: bool,
}

impl ObjectContent for Content {
    fn metadata(&self) -> &ObjectMetadata {
        &self.metadata
    }

    fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, ObjectError>> {
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            let mut file = self.file.take().ok_or(ObjectError::Storage)?;
            let (file, part) = blocking(move || {
                let mut part = vec![0; PART_BYTES];
                loop {
                    match file.read(&mut part) {
                        Ok(length) => {
                            part.truncate(length);
                            return Ok((file, part));
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => return Err(ObjectError::Storage),
                    }
                }
            })
            .await?;
            if part.is_empty() {
                self.ended = true;
                return Ok(None);
            }
            self.file = Some(file);
            Ok(Some(part))
        })
    }
}

/// Opens the file of an object. `None` when there is no such file.
fn open_file(path: &Path, size: u64) -> Result<Option<File>, ObjectError> {
    let checked = || -> io::Result<Option<File>> {
        let named = fs::symlink_metadata(path)?;
        let file = File::open(path)?;
        let opened = file.metadata()?;
        let usable = named.is_file() && opened.is_file() && opened.len() == size;
        Ok(usable.then_some(file))
    };
    match checked() {
        Ok(Some(file)) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(None) | Err(_) => Err(ObjectError::Storage),
    }
}

/// The place of an object below the directory of the objects.
fn file_name(id: ObjectId) -> PathBuf {
    let name = id.to_string();
    Path::new(&name[..2]).join(&name)
}

/// The stored objects of an instance. The start has created the directories.
#[derive(Clone)]
pub struct FileObjectStore {
    db: Database,
    data: PathBuf,
    /// Held by the one cleanup that may run at a time.
    cleanup: Arc<Mutex<()>>,
}

impl FileObjectStore {
    pub fn new(db: Database, data_dir: &Path) -> Self {
        Self {
            db,
            data: data_dir.to_owned(),
            cleanup: Arc::default(),
        }
    }

    fn path(&self, id: ObjectId) -> PathBuf {
        self.data.join(OBJECTS_DIR).join(file_name(id))
    }
}

impl ObjectStore for FileObjectStore {
    fn upload(
        &self,
        object: NewObject,
    ) -> BoxFuture<'_, Result<Box<dyn ObjectUpload>, ObjectError>> {
        Box::pin(async move {
            let id = self.db.new_object_id().await?;
            let path = self.path(id);
            let writer =
                blocking(move || FileWriter::create(Arc::new(RealFiles), path, id, object)).await?;
            let upload: Box<dyn ObjectUpload> = Box::new(Upload(Some(writer)));
            Ok(upload)
        })
    }

    fn find(
        &self,
        id: ObjectId,
        viewer: Option<Viewer>,
    ) -> BoxFuture<'_, Result<Option<FoundObject>, StoreError>> {
        Box::pin(find(self.db.pool(), id, viewer))
    }

    fn open(
        &self,
        id: ObjectId,
    ) -> BoxFuture<'_, Result<Option<Box<dyn ObjectContent>>, ObjectError>> {
        Box::pin(async move {
            let Some(metadata) = self.db.object_metadata(id).await? else {
                return Ok(None);
            };
            let (path, size) = (self.path(id), metadata.size);
            if let Some(file) = blocking(move || open_file(&path, size)).await? {
                let content: Box<dyn ObjectContent> = Box::new(Content {
                    metadata,
                    file: Some(file),
                    ended: false,
                });
                return Ok(Some(content));
            }
            // The object may have been cleaned up in the meantime. A record
            // that is still there has lost its file.
            match self.db.object_metadata(id).await? {
                None => Ok(None),
                Some(_) => Err(ObjectError::Storage),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use server_domain::object::{ObjectPurpose, ObjectVisibility};

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and the rest of the picture";

    /// Records every step and fails the one with the given name.
    #[derive(Default)]
    struct Recorded {
        steps: Mutex<Vec<String>>,
        fails: Option<&'static str>,
    }

    impl Recorded {
        fn step(&self, name: &str, path: &Path) -> io::Result<()> {
            let path = path.to_string_lossy();
            self.steps
                .lock()
                .unwrap()
                .push(format!("{name} {path}").trim_end().to_owned());
            if self.fails == Some(name) {
                Err(io::ErrorKind::StorageFull.into())
            } else {
                Ok(())
            }
        }
    }

    impl Files for Recorded {
        type File = ();
        fn create(&self, path: &Path) -> io::Result<()> {
            self.step("create", path)
        }
        fn write(&self, (): &mut (), _bytes: &[u8]) -> io::Result<()> {
            self.step("write", Path::new(""))
        }
        fn sync(&self, (): &()) -> io::Result<()> {
            self.step("sync", Path::new(""))
        }
        fn sync_dir(&self, path: &Path) -> io::Result<()> {
            self.step("sync_dir", path)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            self.step("remove", path)
        }
    }

    fn picture(purpose: ObjectPurpose) -> NewObject {
        NewObject {
            purpose,
            visibility: ObjectVisibility::Public,
            owner: None,
        }
    }

    fn write(
        files: &Arc<Recorded>,
        purpose: ObjectPurpose,
        parts: &[&[u8]],
    ) -> Result<StagedObject, ObjectError> {
        let id = ObjectId::parse("50000000-0000-0000-0000-000000000001").expect("an id");
        let mut writer =
            FileWriter::create(Arc::clone(files), "50/file".into(), id, picture(purpose))?;
        for part in parts {
            writer.write(part)?;
        }
        writer.finish()
    }

    fn steps(files: &Recorded) -> Vec<String> {
        std::mem::take(&mut files.steps.lock().unwrap())
    }

    #[test]
    fn an_object_is_durable_before_it_can_be_recorded() {
        let files = Arc::new(Recorded::default());
        let staged = write(
            &files,
            ObjectPurpose::GameImage,
            &[&PNG[..5], &PNG[5..], b""],
        )
        .expect("a staged object");
        assert_eq!(staged.size(), PNG.len() as u64);
        assert_eq!(staged.sha256()[..], Sha256::digest(PNG)[..]);
        assert_eq!(staged.format(), ObjectFormat::Png);
        let written = [
            "create 50/file",
            "write",
            "write",
            "write",
            "sync",
            "sync_dir 50",
        ];
        assert_eq!(steps(&files), written);
        drop(staged);
        assert_eq!(steps(&files), ["remove 50/file"], "nobody recorded it");

        let staged = write(&files, ObjectPurpose::GameImage, &[PNG]).expect("a staged object");
        steps(&files);
        let remove = staged.keep().expect("a way to remove it after all");
        assert_eq!(steps(&files), [""; 0], "the commit decides from here");
        remove();
        assert_eq!(steps(&files), ["remove 50/file"]);
    }

    #[test]
    fn a_failure_at_any_step_discards_the_file() {
        for failing in ["write", "sync", "sync_dir"] {
            let files = Arc::new(Recorded {
                fails: Some(failing),
                ..Recorded::default()
            });
            let result = write(&files, ObjectPurpose::GameImage, &[PNG]);
            assert_eq!(result.err(), Some(ObjectError::Storage), "{failing}");
            let steps = steps(&files);
            assert_eq!(steps.last().map(String::as_str), Some("remove 50/file"));
            assert!(steps[steps.len() - 2].starts_with(failing), "{steps:?}");
        }
        // A file that was there before belongs to somebody else.
        let files = Arc::new(Recorded {
            fails: Some("create"),
            ..Recorded::default()
        });
        let result = write(&files, ObjectPurpose::GameImage, &[PNG]);
        assert_eq!(result.err(), Some(ObjectError::Storage));
        assert_eq!(steps(&files), ["create 50/file"]);
    }

    #[test]
    fn unsuitable_bytes_are_refused_and_discarded() {
        let large = vec![b' '; 1024 * 1024];
        let mut parts: Vec<&[u8]> = vec![PNG];
        parts.extend(std::iter::repeat_n(&large[..], 10));
        let cases: [(ObjectPurpose, &[&[u8]], ObjectError); 5] = [
            (ObjectPurpose::Avatar, &[], ObjectError::Empty),
            (ObjectPurpose::SaveRevision, &[b""], ObjectError::Empty),
            (
                ObjectPurpose::Avatar,
                &[b"<svg>", b"</svg>"],
                ObjectError::UnsupportedFormat,
            ),
            (
                ObjectPurpose::Avatar,
                &[b"\x89P"],
                ObjectError::UnsupportedFormat,
            ),
            (ObjectPurpose::Avatar, &parts, ObjectError::TooLarge),
        ];
        for (purpose, parts, expected) in cases {
            let files = Arc::new(Recorded::default());
            assert_eq!(write(&files, purpose, parts).err(), Some(expected));
            let steps = steps(&files);
            assert_eq!(steps.last().map(String::as_str), Some("remove 50/file"));
            assert!(!steps.iter().any(|step| step == "sync"));
        }
    }
}
