// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The name and the logo of the server.

use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::instance::{
    Appearance, AppearanceError, Instance, InstanceSettings, InstanceStore,
};
use server_domain::ports::objects::ObjectError;
use server_domain::record_id::ObjectId;

use crate::logging::Level;
use crate::pictures::Pictures;
use crate::start::Console;

/// Longer names do not fit into the header of the pages.
const MAX_NAME_CHARS: usize = 40;

pub(crate) struct InstanceService {
    pub(crate) store: Arc<dyn InstanceStore>,
    pub(crate) pictures: Pictures,
    pub(crate) external: String,
    pub(crate) console: Console,
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && !name.contains(char::is_control)
}

impl InstanceService {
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
        // The sign-in page shows the logo, so everybody may see it.
        let (purpose, visibility) = (ObjectPurpose::ServerLogo, ObjectVisibility::Public);
        Box::pin(self.pictures.keep(purpose, visibility, picture))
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
