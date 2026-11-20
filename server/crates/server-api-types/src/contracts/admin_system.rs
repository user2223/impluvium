// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Administration probe, overview, search and service health projections.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_library::WorkingLibrarySource;
use crate::enums::GameType;

/// Bare boolean: false is a successful answer to an unauthorized administration probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminAccess(pub bool);

/// Cached user statistics after refreshing missing entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminUserStats {
    /// Active sessions.
    pub active_sessions: u32,
    /// Accounts excluding the system account.
    pub user_count: u32,
}

/// Overview; source options can contain credentials.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminHome {
    /// Total games.
    pub game_count: u32,
    /// Server version.
    pub version: String,
    /// Cached statistics.
    pub user_stats: AdminUserStats,
    /// Full working source records, including options and optional filesystem statistics.
    pub sources: Vec<WorkingLibrarySource>,
}

redacted_debug!(AdminHome, shown: [game_count, version, user_stats], hidden: [sources]);

/// Local catalog search; q is required but may be empty in the inherited handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGameSearchQuery {
    /// Search text.
    pub q: String,
    /// Optional content filter; explicit null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    #[serde(rename = "type")]
    pub kind: Option<GameType>,
}

/// A search hit shared by local and metadata search projections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGameSearchHit {
    /// Catalog or provider id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Object reference or provider URL, preserved as a string.
    pub icon: String,
    /// Short description.
    pub description: String,
    /// Release year.
    pub year: i32,
}

/// The bare local search result array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGameSearchResults(pub Vec<AdminGameSearchHit>);

/// Only a service's name and health; no process, configuration or credentials are returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminServiceHealth {
    /// Registered service name.
    pub name: String,
    /// Last health result.
    pub healthy: bool,
}

/// Bare service health array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminServices(pub Vec<AdminServiceHealth>);
