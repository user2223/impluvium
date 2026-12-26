// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::games::Games;
use server_domain::ports::library::{ArchivableRecord, Change, LibraryWriter};
use server_domain::record_id::GameId;

use crate::logging::Level;
use crate::start::Console;

pub(crate) struct GameService {
    pub(crate) library: Arc<dyn LibraryWriter>,
    pub(crate) console: Console,
}

impl GameService {
    async fn archive(&self, id: GameId) -> Result<Change, StoreError> {
        let mut transaction = self.library.begin().await?;
        let change = transaction.archive(ArchivableRecord::Game(id)).await?;
        transaction.commit().await?;
        Ok(change)
    }

    async fn hide(&self, id: GameId, by: Actor) -> Result<bool, StoreError> {
        let change = self.archive(id).await.inspect_err(|error| {
            let message = format!("game {id} could not be removed: {error}");
            self.console.log(Level::Warn, &message);
        })?;
        if change == Change::Changed {
            let message = format!("game {id} removed");
            self.console.admin_event(&message, by, None);
        }
        Ok(change != Change::NotFound)
    }
}

impl Games for GameService {
    fn remove(&self, id: GameId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(self.hide(id, by))
    }
}
