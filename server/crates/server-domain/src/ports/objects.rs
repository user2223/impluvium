// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Stored objects: pictures, saves and manifests.
//!
//! An object never changes after it was published. Uploading its bytes and
//! recording it are two steps: the upload makes the file durable and gives a
//! [`StagedObject`], and a transaction records that together with whatever
//! refers to it. An object that is never recorded leaves no file behind,
//! unless the server crashes in between.

use core::fmt;
use std::error::Error;

use super::StoreError;
use super::catalog::Viewer;
use super::library::ObjectMetadata;
use crate::credential::BoxFuture;
use crate::object::{ObjectFormat, ObjectPurpose, ObjectVisibility};
use crate::record_id::{ObjectId, UserId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectError {
    /// There were no bytes.
    Empty,
    /// The bytes exceed the limit of the purpose.
    TooLarge,
    /// The bytes are not of a format that the purpose allows.
    UnsupportedFormat,
    /// The file could not be written or read, or it does not match its record.
    Storage,
    /// The record could not be read.
    Store(StoreError),
}

impl fmt::Display for ObjectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the object is empty"),
            Self::TooLarge => formatter.write_str("the object is too large"),
            Self::UnsupportedFormat => formatter.write_str("the object has an unsupported format"),
            Self::Storage => formatter.write_str("the file of the object is not usable"),
            Self::Store(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for ObjectError {}

impl From<StoreError> for ObjectError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// What the bytes to be uploaded are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewObject {
    pub purpose: ObjectPurpose,
    pub visibility: ObjectVisibility,
    pub owner: Option<UserId>,
}

/// Removes the file of an object.
pub type Removal = Box<dyn FnOnce() + Send + Sync>;

/// A complete and durable file that no record refers to yet. Dropping this
/// removes the file.
pub struct StagedObject {
    id: ObjectId,
    object: NewObject,
    format: ObjectFormat,
    sha256: [u8; 32],
    size: u64,
    remove: Option<Removal>,
}

impl Drop for StagedObject {
    fn drop(&mut self) {
        if let Some(remove) = self.remove.take() {
            remove();
        }
    }
}

impl StagedObject {
    pub fn new(
        id: ObjectId,
        object: NewObject,
        format: ObjectFormat,
        sha256: [u8; 32],
        size: u64,
        remove: Removal,
    ) -> Self {
        Self {
            id,
            object,
            format,
            sha256,
            size,
            remove: Some(remove),
        }
    }

    pub const fn id(&self) -> ObjectId {
        self.id
    }

    pub const fn object(&self) -> NewObject {
        self.object
    }

    pub const fn format(&self) -> ObjectFormat {
        self.format
    }

    pub const fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Keeps the file from now on, whatever happens to this value. The store
    /// calls this right before it commits, because the commit may succeed
    /// without anybody waiting for it. The result removes the file after all
    /// and is meant for a commit that was clearly refused.
    pub fn keep(mut self) -> Option<Removal> {
        self.remove.take()
    }
}

impl fmt::Debug for StagedObject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StagedObject")
            .field("id", &self.id)
            .field("object", &self.object)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// An upload under way. Dropping it, or any error, discards what was written.
pub trait ObjectUpload: Send {
    fn write(&mut self, bytes: Vec<u8>) -> BoxFuture<'_, Result<(), ObjectError>>;

    /// Checks the whole object and makes it durable.
    fn finish(self: Box<Self>) -> BoxFuture<'static, Result<StagedObject, ObjectError>>;
}

/// The bytes of an object, from a file that is already open.
pub trait ObjectContent: Send {
    fn metadata(&self) -> &ObjectMetadata;

    /// The next part, or `None` at the end.
    fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, ObjectError>>;
}

/// What is known about an object without its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundObject {
    pub metadata: ObjectMetadata,
    /// Whether the viewer may see a game that has this picture.
    pub in_visible_game: bool,
}

pub trait ObjectStore: Send + Sync {
    /// Starts an upload. It holds no lock and no transaction, so a slow sender
    /// delays nobody.
    fn upload(
        &self,
        object: NewObject,
    ) -> BoxFuture<'_, Result<Box<dyn ObjectUpload>, ObjectError>>;

    /// Looks an object up without touching its file. The caller decides from
    /// the answer whether it may be read. Without a viewer no game counts.
    fn find(
        &self,
        id: ObjectId,
        viewer: Option<Viewer>,
    ) -> BoxFuture<'_, Result<Option<FoundObject>, StoreError>>;

    /// Opens an object that may be read, or gives `None` if there is none.
    fn open(
        &self,
        id: ObjectId,
    ) -> BoxFuture<'_, Result<Option<Box<dyn ObjectContent>>, ObjectError>>;
}

/// A server without objects, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoObjects;

impl ObjectStore for NoObjects {
    fn upload(&self, _: NewObject) -> BoxFuture<'_, Result<Box<dyn ObjectUpload>, ObjectError>> {
        Box::pin(async { Err(StoreError::Unavailable.into()) })
    }

    fn find(
        &self,
        _: ObjectId,
        _: Option<Viewer>,
    ) -> BoxFuture<'_, Result<Option<FoundObject>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn open(
        &self,
        _: ObjectId,
    ) -> BoxFuture<'_, Result<Option<Box<dyn ObjectContent>>, ObjectError>> {
        Box::pin(async { Err(StoreError::Unavailable.into()) })
    }
}

/// Whether an unusually large cleanup may go ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupLimit {
    /// Trash nothing if more than 50 objects and more than a fifth of all of
    /// them would go. That much points to a mistake.
    Respect,
    /// A person has confirmed this cleanup.
    Ignore,
}

/// A number of things and the names of the first few.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub count: u64,
    pub first: Vec<String>,
}

impl Listing {
    /// The largest number of names that are kept.
    pub const NAMES: usize = 20;

    pub fn add(&mut self, name: &str) {
        self.count += 1;
        if self.first.len() < Self::NAMES {
            self.first.push(name.to_owned());
        }
    }
}

/// What a cleanup did and found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Unused objects whose record is gone and whose file is now in the trash.
    pub trashed: u64,
    /// Objects whose time in the trash was over and whose file is gone.
    pub removed: u64,
    /// The number of unused objects, if the limit kept them.
    pub held_back: Option<u64>,
    /// Objects without their file.
    pub lost: Listing,
    /// Files that belong to no object. They are never removed.
    pub unknown: Listing,
}

/// Removes objects that nothing refers to any more.
pub trait ObjectCleanup: Send + Sync {
    /// Completes earlier cleanups, moves unused objects that are older than
    /// seven days to the trash, and compares the files with the records. After
    /// 14 days in the trash a file is removed for good. One run waits for
    /// another, and an interrupted one is completed by the next.
    fn clean_up(&self, limit: CleanupLimit) -> BoxFuture<'_, Result<CleanupReport, ObjectError>>;
}
