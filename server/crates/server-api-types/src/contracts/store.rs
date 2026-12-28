// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The list of games that people see, and the games that the store puts first.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::object::ObjectReference;
use crate::time::Timestamp;

/// The order of a list of games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum GameOrder {
    /// By name.
    Name,
    /// The game that was added last comes first.
    Newest,
}

/// Which part of a list of games to show. All values are strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameListQuery {
    /// Text in the name, in any letter case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    /// By name without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sort: Option<GameOrder>,
    /// The number of games to leave out, 0 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skip: Option<String>,
    /// The number of games in the answer, 50 without it and at most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<String>,
}

impl GameListQuery {
    /// Parses ASCII digit paging strings, refusing signs, whitespace and numeric coercions.
    ///
    /// # Errors
    ///
    /// A paging value is not an unsigned 32-bit decimal integer.
    pub fn window(&self) -> Result<(u32, u32), std::num::ParseIntError> {
        let skip = super::paging_integer(self.skip.as_deref().unwrap_or("0"))?;
        let limit = super::paging_integer(self.limit.as_deref().unwrap_or("50"))?;
        Ok((skip, limit.min(50)))
    }
}

/// What the server knows about a game that somebody may see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameCard {
    /// The game id.
    pub id: String,
    /// The name of the game.
    pub name: String,
    /// When it was added.
    pub added: Timestamp,
}

/// One part of a list of games.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameList {
    /// The games of this part.
    pub results: Vec<GameCard>,
    /// The number of games in the whole list.
    pub count: u32,
}

/// The smaller developer/publisher projection used in featured cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FeaturedCompany {
    /// The company id.
    pub id: String,
    /// The name.
    pub m_name: String,
}

/// The selected fields of a featured game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FeaturedGame {
    /// The game id.
    pub id: String,
    /// The name.
    pub m_name: String,
    /// The short description.
    pub m_short_description: String,
    /// The cover object reference.
    pub m_cover_object_id: ObjectReference,
    /// The banner object reference.
    pub m_banner_object_id: ObjectReference,
    /// The developers.
    pub developers: Vec<FeaturedCompany>,
    /// The publishers.
    pub publishers: Vec<FeaturedCompany>,
}

/// The featured handler returns a bare array, ordered by import date descending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FeaturedGames(pub Vec<FeaturedGame>);
