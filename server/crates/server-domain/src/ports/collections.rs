// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The games that people keep for themselves: one library for each account, and
//! as many collections as they like.

use super::StoreError;
use super::catalog::{CardQuery, Cards, Viewer};
use crate::credential::BoxFuture;
use crate::record_id::{CollectionId, GameId, UserId};

/// One of the lists of an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnList {
    /// It comes into being with its first game and has no id that anybody sees.
    Library,
    Collection(CollectionId),
}

/// The games in a list of this account. The list of another account has no
/// games here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListFilter {
    pub owner: UserId,
    pub list: OwnList,
}

/// The name of a collection: one line of 1 to 100 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionName(String);

impl CollectionName {
    pub const MAX_CHARS: usize = 100;

    /// Leaves out white space around the name.
    pub fn parse(text: &str) -> Option<Self> {
        let name = text.trim();
        let fits = !name.is_empty() && name.chars().count() <= Self::MAX_CHARS;
        (fits && !name.contains(char::is_control)).then(|| Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an account sees of one of its lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListSummary {
    /// Without those that are hidden from the account.
    pub games: u64,
    /// Whether the game that was asked for is among them.
    pub holds_game: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSummary {
    pub id: CollectionId,
    pub name: String,
    pub summary: ListSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnLists {
    pub library: ListSummary,
    /// By name.
    pub collections: Vec<CollectionSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedGames {
    /// The library has none.
    pub name: Option<String>,
    pub cards: Cards,
}

/// The lists of the account that looks, and nobody else's. A list of another
/// account answers like one that does not exist, for administrators as well.
pub trait Collections: Send + Sync {
    /// With a game, each list also says whether that one is in it.
    fn lists(
        &self,
        viewer: Viewer,
        game: Option<GameId>,
    ) -> BoxFuture<'_, Result<OwnLists, StoreError>>;

    /// `None` without such a list. The library is always there.
    fn games(
        &self,
        viewer: Viewer,
        list: OwnList,
        query: CardQuery,
    ) -> BoxFuture<'_, Result<Option<ListedGames>, StoreError>>;

    fn create(
        &self,
        viewer: Viewer,
        name: CollectionName,
    ) -> BoxFuture<'_, Result<CollectionId, StoreError>>;

    /// Deletes a collection, but none of its games. `false` without such a one.
    fn delete(&self, viewer: Viewer, id: CollectionId) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// Puts a game into a list, unless it is there. `false` without such a
    /// list, and for a game that this account may not see.
    fn add(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>>;

    /// Takes a game out of a list, if it is there. `false` without such a list.
    fn remove(
        &self,
        viewer: Viewer,
        list: OwnList,
        game: GameId,
    ) -> BoxFuture<'_, Result<bool, StoreError>>;
}

/// A server without accounts, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCollections;

impl Collections for NoCollections {
    fn lists(&self, _: Viewer, _: Option<GameId>) -> BoxFuture<'_, Result<OwnLists, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn games(
        &self,
        _: Viewer,
        _: OwnList,
        _: CardQuery,
    ) -> BoxFuture<'_, Result<Option<ListedGames>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn create(
        &self,
        _: Viewer,
        _: CollectionName,
    ) -> BoxFuture<'_, Result<CollectionId, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn delete(&self, _: Viewer, _: CollectionId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn add(&self, _: Viewer, _: OwnList, _: GameId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn remove(&self, _: Viewer, _: OwnList, _: GameId) -> BoxFuture<'_, Result<bool, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_line_with_something_in_it() {
        let parsed = |text: &str| CollectionName::parse(text).map(|name| name.as_str().to_owned());
        assert_eq!(
            parsed("  To play \u{e4}\n").as_deref(),
            Some("To play \u{e4}")
        );
        assert_eq!(
            parsed(&"\u{e4}".repeat(100)).map(|name| name.len()),
            Some(200)
        );
        for bad in ["", " \t ", "a\nb", "a\0b", &"a".repeat(101)] {
            assert_eq!(parsed(bad), None, "{bad:?}");
        }
    }
}
