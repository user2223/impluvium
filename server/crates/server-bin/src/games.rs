// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use std::collections::HashMap;
use std::sync::Arc;

use server_domain::credential::BoxFuture;
use server_domain::ports::StoreError;
use server_domain::ports::accounts::Actor;
use server_domain::ports::games::{GamePage, GameQuery, Games, ListedGame};
use server_domain::ports::library::{
    ArchivableRecord, Archived, Change, GameFilter, GameScope, LibraryReader, LibraryWriter,
};
use server_domain::ports::sources::SourceStore;
use server_domain::record_id::GameId;

use crate::logging::Level;
use crate::start::Console;

pub(crate) struct GameService {
    pub(crate) reader: Arc<dyn LibraryReader>,
    pub(crate) sources: Arc<dyn SourceStore>,
    pub(crate) writer: Arc<dyn LibraryWriter>,
    pub(crate) console: Console,
}

impl GameService {
    async fn page(&self, query: GameQuery) -> Result<GamePage, StoreError> {
        let scope = GameScope {
            archived: Archived::Hidden,
            restricted_for: None,
        };
        let filter = GameFilter {
            library_source: query.source,
            name_contains: query.name,
            ..GameFilter::default()
        };
        let (sort, direction) = (query.sort, query.direction);
        let list = self
            .reader
            .games(scope, &filter, sort, direction, query.window)
            .await?;
        let sources = self.sources.sources().await?;
        let names: HashMap<_, _> = sources
            .into_iter()
            .map(|source| (source.id, source.name))
            .collect();
        let games = list.games.into_iter().map(|game| ListedGame {
            id: game.id,
            name: game.fields.name,
            // Without a name the source was removed just now, and the game with it.
            source_name: names
                .get(&game.library_source_id)
                .cloned()
                .unwrap_or_default(),
            source: game.library_source_id,
            folder: game.relative_path,
            added_at: game.created_at,
        });
        Ok(GamePage {
            games: games.collect(),
            total: list.total,
        })
    }

    async fn archive(&self, id: GameId) -> Result<Change, StoreError> {
        let mut transaction = self.writer.begin().await?;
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
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>> {
        Box::pin(self.page(query))
    }

    fn remove(&self, id: GameId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(self.hide(id, by))
    }
}
