// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use super::accounts::Actor;
use super::library::{GameSort, ListWindow, SortDirection};
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::record_id::{GameId, LibrarySourceId};

/// Which games to list, and in which order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameQuery {
    /// Text in the name, in any letter case.
    pub name: Option<String>,
    pub source: Option<LibrarySourceId>,
    pub sort: GameSort,
    pub direction: SortDirection,
    pub window: ListWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedGame {
    pub id: GameId,
    pub name: String,
    pub source: LibrarySourceId,
    pub source_name: String,
    pub folder: String,
    pub added_at: UnixMicros,
}

/// One part of the list and the size of all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePage {
    pub games: Vec<ListedGame>,
    pub total: u64,
}

pub trait Games: Send + Sync {
    /// All games that are not archived, whatever ratings somebody may see. Never
    /// looks at the disk.
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>>;

    /// Hides a game and everything that belongs to it. Adding its folder again
    /// brings it back. `false` when there is no such game.
    fn remove(&self, id: GameId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>>;
}

/// A server without games, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGames;

impl Games for NoGames {
    fn list(&self, _: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn remove(&self, _: GameId, _: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}
