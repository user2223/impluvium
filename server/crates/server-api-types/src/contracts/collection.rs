// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The library and the collections of the account that asks.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::store::GameCard;

/// Which game to look for in the lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionQuery {
    /// The game id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub game: Option<String>,
}

/// The JSON body for creating a collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCreate {
    /// The name, one line of 1 to 100 characters.
    pub name: String,
}

/// The answer to creating a collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCreated {
    /// The collection id.
    pub id: String,
}

/// The JSON body of all four entry writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionGameId {
    /// The game id.
    pub id: String,
}

/// What the account sees of its library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySummary {
    /// The number of games in it.
    pub games: u32,
    /// Whether the game of the query is in it. False without one.
    pub has_game: bool,
}

/// What the account sees of one of its collections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionSummary {
    /// The collection id.
    pub id: String,
    /// The name.
    pub name: String,
    /// The number of games in it.
    pub games: u32,
    /// Whether the game of the query is in it. False without one.
    pub has_game: bool,
}

/// The library and all collections, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionOverview {
    /// The library.
    pub library: LibrarySummary,
    /// The other collections.
    pub collections: Vec<CollectionSummary>,
}

/// One part of the games in a collection or in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionGames {
    /// The name of the collection. The library has none.
    pub name: Option<String>,
    /// The games of this part.
    pub results: Vec<GameCard>,
    /// The number of games in the whole collection.
    pub count: u32,
}
