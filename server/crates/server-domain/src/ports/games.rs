// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games as an administrator manages them.

use super::StoreError;
use super::accounts::Actor;
use crate::credential::BoxFuture;
use crate::record_id::GameId;

pub trait Games: Send + Sync {
    /// Hides a game and everything that belongs to it. Adding its folder again
    /// brings it back. `false` when there is no such game.
    fn remove(&self, id: GameId, by: Actor) -> BoxFuture<'_, Result<bool, StoreError>>;
}

/// A server without games, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGames;

impl Games for NoGames {
    fn remove(&self, _: GameId, _: Actor) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}
