// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The pictures that administrators upload.

use std::sync::Arc;

use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::library::LibraryWriter;
use server_domain::ports::objects::{NewObject, ObjectError, ObjectStore};
use server_domain::record_id::ObjectId;

use crate::logging::Level;
use crate::start::Console;

#[derive(Clone)]
pub(crate) struct Pictures {
    pub(crate) library: Arc<dyn LibraryWriter>,
    pub(crate) objects: Arc<dyn ObjectStore>,
    pub(crate) console: Console,
}

impl Pictures {
    /// Keeps the file and then its record. Without a use the next cleanups
    /// remove both.
    pub(crate) async fn keep(
        &self,
        purpose: ObjectPurpose,
        visibility: ObjectVisibility,
        picture: Vec<u8>,
    ) -> Result<ObjectId, ObjectError> {
        let kept = self.store(purpose, visibility, picture).await;
        if let Err(error @ (ObjectError::Storage | ObjectError::Store(_))) = &kept {
            let message = format!("a picture could not be stored: {error}");
            self.console.log(Level::Warn, &message);
        }
        kept
    }

    async fn store(
        &self,
        purpose: ObjectPurpose,
        visibility: ObjectVisibility,
        picture: Vec<u8>,
    ) -> Result<ObjectId, ObjectError> {
        let object = NewObject {
            purpose,
            visibility,
            owner: None,
        };
        let mut upload = self.objects.upload(object).await?;
        upload.write(picture).await?;
        let staged = upload.finish().await?;
        let mut transaction = self.library.begin().await?;
        let id = transaction.add_object(staged).await?;
        transaction.commit().await?;
        Ok(id)
    }
}
