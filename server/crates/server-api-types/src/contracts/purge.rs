// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Permanent deletion in two steps: a preview shows what goes, and its token
//! confirms exactly that.

use std::fmt;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::dec64::DecU64;
use crate::time::Timestamp;

/// What goes with the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PurgeImpact {
    /// Games.
    pub games: u32,
    /// Versions of games.
    pub versions: u32,
    /// Accounts that lose data. For an account this is the account itself.
    pub users: u32,
    /// Slots for saves.
    pub save_slots: u32,
    /// Saves, older ones included.
    pub save_revisions: u32,
    /// The recorded playtime.
    pub playtime_seconds: DecU64,
    /// Screenshots.
    pub screenshots: u32,
    /// Collections that are deleted or lose a game.
    pub collections: u32,
    /// Devices that are deleted or were the last to use a slot.
    pub devices: u32,
}

/// A game that still needs something of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DependentGame {
    /// The id of the game.
    pub id: String,
    /// The name of the game.
    pub name: String,
}

/// `GET …/purge-impact`: what a permanent deletion removes.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PurgePreview {
    /// The record can be deleted.
    Ready {
        /// What goes with it.
        impact: PurgeImpact,
        /// Confirms the deletion. Only the person who asked can use it, and once.
        impact_token: String,
        /// When the token runs out.
        expires_at: Timestamp,
    },
    /// Other games need something of the record.
    InUse {
        /// These games.
        games: Vec<DependentGame>,
    },
}

impl fmt::Debug for PurgePreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ready {
                impact, expires_at, ..
            } => formatter
                .debug_struct("Ready")
                .field("impact", impact)
                .field("impact_token", &format_args!("[redacted]"))
                .field("expires_at", expires_at)
                .finish(),
            Self::InUse { games } => formatter
                .debug_struct("InUse")
                .field("games", games)
                .finish(),
        }
    }
}

/// `POST …/purge`: deletes what the preview showed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PurgeConfirmation {
    /// The token of the preview.
    pub impact_token: String,
}

redacted_debug!(PurgeConfirmation, shown: [], hidden: [impact_token]);
