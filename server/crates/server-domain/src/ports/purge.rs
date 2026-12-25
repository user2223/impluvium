// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Permanent deletion of archived records and disabled accounts.
//!
//! It takes two steps. A preview shows what will be lost and hands out a
//! token. Presenting the token deletes exactly what the preview covered. If
//! anything about it has changed since then, nothing is deleted and a new
//! preview is needed.
//!
//! Files are never deleted here: neither the library's nor those of stored
//! objects.

use core::fmt;
use core::time::Duration;

use super::accounts::SessionKey;
use super::{StoreError, UnixMicros};
use crate::credential::BoxFuture;
use crate::record_id::{GameId, LibrarySourceId, UserId, VersionId};

/// How long the token of a preview stays valid.
pub const PURGE_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);

/// The secret returned by a preview and presented to confirm it. The store
/// keeps only its hash.
#[derive(Clone, PartialEq, Eq)]
pub struct PurgeToken(String);

impl PurgeToken {
    pub fn new(secret: String) -> Self {
        Self(secret)
    }

    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PurgeToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PurgeToken(<redacted>)")
    }
}

/// What to delete, together with everything below it. Records below the target
/// go with it whether or not they are archived themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeTarget {
    LibrarySource(LibrarySourceId),
    Game(GameId),
    Version(VersionId),
    User(UserId),
}

/// What a deletion takes with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeImpact {
    pub games: u64,
    pub versions: u64,
    /// Accounts that lose data. For an account this is the account itself.
    pub users: u64,
    pub save_slots: u64,
    pub save_revisions: u64,
    pub playtime_seconds: u64,
    pub screenshots: u64,
    /// Collections that are deleted or lose a game.
    pub collections: u64,
    /// Devices that are deleted or were the last to use a save slot.
    pub devices: u64,
}

/// A game that still needs something the deletion would remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependentGame {
    pub id: GameId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurgePreview {
    NotFound,
    /// The target has to be archived first, or disabled if it is an account.
    NotArchived,
    /// Versions of these games use a version of the target as their emulator or
    /// dependency, or take files from its library source.
    InUse(Vec<DependentGame>),
    Ready {
        impact: PurgeImpact,
        token: PurgeToken,
        expires_at: UnixMicros,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeOutcome {
    Purged,
    /// The token is unknown, used or expired, or it was given to another person
    /// or for another target.
    InvalidToken,
    /// The preview no longer describes what would be deleted.
    Changed,
    /// The session that asked is not the one of an administrator any more.
    SessionEnded,
}

/// Deletes records for good. The caller has already checked that the person
/// may do this.
pub trait PurgeStore: Send + Sync {
    /// Shows what a deletion would remove. Without a reason against it, the
    /// answer has a token for this person and target, which replaces an earlier
    /// one.
    fn preview_purge(
        &self,
        actor: UserId,
        target: PurgeTarget,
    ) -> BoxFuture<'_, Result<PurgePreview, StoreError>>;

    /// Deletes what the token confirms, entirely or not at all. It waits for
    /// running changes and keeps others out until it is done. Any answer but
    /// [`PurgeOutcome::Purged`] means that nothing was deleted; so does an
    /// error other than [`StoreError::OutcomeUnknown`]. A failed attempt does
    /// not use up the token.
    ///
    /// Whoever asks in the browser gives the session. It must still belong to
    /// an administrator when nothing else runs any more.
    fn purge<'a>(
        &'a self,
        actor: UserId,
        session: Option<SessionKey>,
        target: PurgeTarget,
        token: &'a PurgeToken,
    ) -> BoxFuture<'a, Result<PurgeOutcome, StoreError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_the_confirmation_secret() {
        let token = PurgeToken::new("synthetic-secret".into());
        assert_eq!(format!("{token:?}"), "PurgeToken(<redacted>)");
        assert_eq!(token.secret(), "synthetic-secret");
    }
}
