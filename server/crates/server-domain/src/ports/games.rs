// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use super::accounts::Actor;
use super::library::{GamePatch, GameSort, ListWindow, SortDirection};
use super::objects::ObjectError;
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::record_id::{GameId, LibrarySourceId, ObjectId};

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

/// Everything about a game that an administrator edits, and where it lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedGame {
    pub listed: ListedGame,
    pub short_description: String,
    /// Markdown.
    pub description: String,
    pub released_at: Option<UnixMicros>,
    pub featured: bool,
    pub cover: Option<ObjectId>,
    pub banner: Option<ObjectId>,
    /// In the order in which they are shown.
    pub images: Vec<ObjectId>,
}

/// A part of a game that an administrator writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameField {
    Name,
    ShortDescription,
    Description,
    Cover,
    Banner,
    Images,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    /// It is empty, too long or not usable, or no picture for a game.
    Invalid(GameField),
    /// The text shows a picture of this server. The cleanup does not see such
    /// a use and would remove the picture.
    OwnPicture(GameField),
    /// There is no such game, or it was removed.
    NotFound,
    /// Perhaps only the answer got lost.
    Unavailable,
}

pub trait Games: Send + Sync {
    /// All games that are not archived, whatever ratings somebody may see. Never
    /// looks at the disk.
    fn list(&self, query: GameQuery) -> BoxFuture<'_, Result<GamePage, StoreError>>;

    /// `None` when there is no such game or it was removed.
    fn game(&self, id: GameId) -> BoxFuture<'_, Result<Option<EditedGame>, StoreError>>;

    /// Changes only what the patch names, and nothing at all if any of it is
    /// refused.
    fn edit(
        &self,
        id: GameId,
        patch: GamePatch,
        by: Actor,
    ) -> BoxFuture<'_, Result<EditedGame, EditError>>;

    /// Keeps a picture for a game that is about to be changed.
    fn upload_picture(&self, picture: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>>;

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

    fn game(&self, _: GameId) -> BoxFuture<'_, Result<Option<EditedGame>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn edit(
        &self,
        _: GameId,
        _: GamePatch,
        _: Actor,
    ) -> BoxFuture<'_, Result<EditedGame, EditError>> {
        Box::pin(async { Err(EditError::Unavailable) })
    }

    fn upload_picture(&self, _: Vec<u8>) -> BoxFuture<'_, Result<ObjectId, ObjectError>> {
        Box::pin(async { Err(StoreError::Unavailable.into()) })
    }

    fn remove(&self, _: GameId, _: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}
