// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The name and the logo of the server, and the pictures that administrators
//! upload.

use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::instance::{
    Appearance, AppearanceError, Instance, InstanceSettings, InstanceStore,
};
use server_domain::ports::library::LibraryWriter;
use server_domain::ports::objects::{NewObject, ObjectError, ObjectStore};
use server_domain::record_id::ObjectId;

use crate::logging::Level;
use crate::start::Console;

/// Longer names do not fit into the header of the pages.
const MAX_NAME_CHARS: usize = 40;

pub(crate) struct InstanceService {
    store: Arc<dyn InstanceStore>,
    library: Arc<dyn LibraryWriter>,
    objects: Arc<dyn ObjectStore>,
    external: String,
    console: Console,
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && !name.contains(char::is_control)
}

impl InstanceService {
    pub(crate) fn new<S>(
        store: Arc<S>,
        objects: Arc<dyn ObjectStore>,
        external: String,
        console: Console,
    ) -> Self
    where
        S: InstanceStore + LibraryWriter + 'static,
    {
        Self {
            library: Arc::clone(&store) as Arc<dyn LibraryWriter>,
            store,
            objects,
            external,
            console,
        }
    }

    async fn change(&self, mut appearance: Appearance, by: Actor) -> Result<(), AppearanceError> {
        appearance.name = appearance.name.trim().to_owned();
        if !is_name(&appearance.name) {
            return Err(AppearanceError::InvalidName);
        }
        match self.store.set_appearance(&appearance).await {
            Ok(true) => {
                self.console
                    .admin_event("name and logo of the server set", by, None);
                Ok(())
            }
            Ok(false) => Err(AppearanceError::UnknownLogo),
            Err(error) => {
                let message = format!("the name and the logo could not be set: {error}");
                self.console.log(Level::Warn, &message);
                Err(AppearanceError::Unavailable)
            }
        }
    }

    /// Keeps the file and then its record. Without a use the next cleanups
    /// remove both.
    async fn keep(&self, object: NewObject, picture: Vec<u8>) -> Result<ObjectId, ObjectError> {
        let mut upload = self.objects.upload(object).await?;
        upload.write(picture).await?;
        let staged = upload.finish().await?;
        let mut transaction = self.library.begin().await?;
        let id = transaction.add_object(staged).await?;
        transaction.commit().await?;
        Ok(id)
    }
}

impl Instance for InstanceService {
    fn external_address(&self) -> &str {
        &self.external
    }

    fn settings(&self) -> BoxFuture<'_, Result<InstanceSettings, StoreError>> {
        self.store.settings()
    }

    fn set_appearance(
        &self,
        appearance: Appearance,
        by: Actor,
    ) -> BoxFuture<'_, Result<(), AppearanceError>> {
        Box::pin(self.change(appearance, by))
    }

    fn upload_logo(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        Box::pin(async move {
            // The sign-in page shows the logo, so everybody may see it.
            let logo = NewObject {
                purpose: ObjectPurpose::ServerLogo,
                visibility: ObjectVisibility::Public,
                owner: None,
            };
            let kept = self.keep(logo, picture).await;
            if let Err(error @ (ObjectError::Storage | ObjectError::Store(_))) = &kept {
                let message = format!("a logo could not be stored: {error}");
                self.console.log(Level::Warn, &message);
            }
            kept
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_short_and_visible() {
        for name in ["impluvium", "Spiele im Keller", &"ü".repeat(MAX_NAME_CHARS)] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "two\nlines", &"x".repeat(MAX_NAME_CHARS + 1)] {
            assert!(!is_name(name), "{name}");
        }
    }
}
