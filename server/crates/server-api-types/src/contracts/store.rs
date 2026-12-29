// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games that people see: in lists, on their own page, and those that administrators recommend.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::object::ObjectReference;
use crate::time::{Day, Timestamp};

/// The order of a list of games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum GameOrder {
    /// By name.
    Name,
    /// The game that was added last comes first.
    Newest,
    /// The game that was released last comes first. Games without that day are at the end.
    Released,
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

/// A game in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameCard {
    /// The game id.
    pub id: String,
    /// The name of the game.
    pub name: String,
    /// When it was added.
    pub added: Timestamp,
    /// The picture for the lists, always present and nullable.
    pub cover: Option<ObjectReference>,
}

/// What the page of a game shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameDetails {
    /// The game id.
    pub id: String,
    /// The name of the game.
    pub name: String,
    /// When it was added.
    pub added: Timestamp,
    /// One line about the game, possibly empty.
    pub short_description: String,
    /// Markdown, possibly empty.
    pub description: String,
    /// The day on which it was released, always present and nullable.
    pub released: Option<Day>,
    /// The picture for the lists, always present and nullable.
    pub cover: Option<ObjectReference>,
    /// The picture behind the name, always present and nullable.
    pub banner: Option<ObjectReference>,
    /// The other pictures in their order.
    pub images: Vec<ObjectReference>,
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

/// The games that administrators recommend, the last one added first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FeaturedGames(pub Vec<GameCard>);
