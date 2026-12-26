// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library sources: the folders in which the server finds games.
//!
//! The server only reads there. What it finds changes no game, and a source
//! that cannot be read keeps all of its games.

use std::path::Path;

use super::StoreError;
use super::accounts::Actor;
use super::library::LibrarySourceFields;
use crate::credential::BoxFuture;
use crate::record_id::{GameId, LibrarySourceId};

/// A source that is not archived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedSource {
    pub id: LibrarySourceId,
    pub name: String,
    pub root: String,
    /// Its games, without the archived ones.
    pub games: u64,
}

/// What keeps a folder from becoming a source, with its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    /// Another source has this folder.
    Source(String),
    /// A source that was removed has this folder.
    RemovedSource(String),
    /// The folder, or one above it, is a game.
    Game(String),
    /// A game of the source would be where this other source is, or above it.
    InnerSource(String),
}

/// What became of a change to a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedSource {
    Saved(ListedSource),
    Blocked(Obstacle),
    NotFound,
}

/// A game and its folder in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownFolder {
    pub game: GameId,
    pub folder: String,
    pub name: String,
    pub archived: bool,
}

/// What the database knows about a source that is not archived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownSource {
    pub root: String,
    pub games: Vec<KnownFolder>,
    /// The folders of all other sources that are not archived.
    pub other_roots: Vec<String>,
    /// The names of all games that are not archived, whatever their source.
    pub names: Vec<String>,
}

/// Whether a folder of a source is another source itself, or has one in it.
/// Such a folder is never a game.
pub fn has_source(root: &str, folder: &str, other_roots: &[String]) -> bool {
    let folder = Path::new(root).join(folder);
    let mut others = other_roots.iter();
    others.any(|other| Path::new(other).starts_with(&folder))
}

/// A folder that becomes a game with this name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedGame {
    pub folder: String,
    pub name: String,
}

/// What became of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderOutcome {
    Added,
    /// The archived game of this folder is back, with the name it had.
    Restored,
    AlreadyThere,
    /// The source has no such folder, or another source is there.
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddedGames {
    /// One outcome for each folder, in the same order.
    Added(Vec<FolderOutcome>),
    /// The source has another folder by now, or is archived. Nothing was added.
    SourceChanged,
}

/// Sources change only while nothing else writes, so no game is added to one at
/// the same time.
pub trait SourceStore: Send + Sync {
    /// All sources that are not archived, ordered by name.
    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>>;

    /// Whether an archived source has this folder.
    fn is_removed<'a>(&'a self, root: &'a str) -> BoxFuture<'a, Result<bool, StoreError>>;

    fn known_source(
        &self,
        id: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<KnownSource>, StoreError>>;

    /// Adds a source. An archived one with the same folder comes back instead,
    /// with its games and the new name.
    fn add_source<'a>(
        &'a self,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<SavedSource, StoreError>>;

    /// Changes name and folder. The games stay and belong to the folders with
    /// the same names in the new place.
    fn change_source<'a>(
        &'a self,
        id: LibrarySourceId,
        fields: &'a LibrarySourceFields,
    ) -> BoxFuture<'a, Result<SavedSource, StoreError>>;

    /// Archives a source with its games and gives their number, or deletes a
    /// source that never had any. `None` when there is no such source.
    fn remove_source(&self, id: LibrarySourceId) -> BoxFuture<'_, Result<Option<u64>, StoreError>>;

    /// Turns folders that exist into games, all at once, as long as the source
    /// still has this folder.
    fn add_games<'a>(
        &'a self,
        id: LibrarySourceId,
        root: &'a str,
        games: &'a [WantedGame],
    ) -> BoxFuture<'a, Result<AddedGames, StoreError>>;
}

/// Why a folder cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProblem {
    /// It is not in the library directory, or a link leads to it. The answer is
    /// the same whether or not there is such a folder.
    Outside,
    NotFound,
    /// The server may not read it, or reading failed.
    NotReadable,
    /// The drive did not answer in time.
    NoAnswer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Ready,
    /// There is no folder at all, although the source has games. A drive that
    /// is not mounted looks like this.
    Empty,
    Problem(FolderProblem),
}

/// A folder that is no game at the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeFolder {
    pub folder: String,
    /// The name of the archived game, or one made from the name of the folder.
    pub name: String,
    /// The folder belongs to an archived game.
    pub archived: bool,
}

/// What a source holds right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceContents {
    pub state: SourceState,
    /// Ordered by folder.
    pub free: Vec<FreeFolder>,
    /// Games without their folder. Only known if the source is ready.
    pub missing: Vec<KnownFolder>,
    /// Files, links and other entries that cannot be games.
    pub skipped: u64,
    /// The names of all games of all sources, so that none is given twice by
    /// mistake.
    pub names: Vec<String>,
}

/// The place in which sources may be, and as whom the server reads there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPlace {
    pub directory: String,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    InvalidName,
    Folder(FolderProblem),
    Blocked(Obstacle),
    NotFound,
    /// Perhaps only the answer got lost.
    Unavailable,
}

pub trait Sources: Send + Sync {
    fn place(&self) -> LibraryPlace;

    /// All sources, without a look at the disk.
    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>>;

    fn add(
        &self,
        fields: LibrarySourceFields,
        by: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>>;

    fn change(
        &self,
        id: LibrarySourceId,
        fields: LibrarySourceFields,
        by: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>>;

    /// Hides a source with its games. Entering its folder again brings them
    /// back.
    fn remove(&self, id: LibrarySourceId, by: Actor) -> BoxFuture<'_, Result<(), SourceError>>;

    /// Reads the folder of a source. `None` when there is no such source.
    fn contents(
        &self,
        id: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<SourceContents>, StoreError>>;

    /// Turns folders into games. `root` is the folder that the source had when
    /// they were chosen. Doing it twice changes nothing more.
    fn add_games(
        &self,
        id: LibrarySourceId,
        root: String,
        games: Vec<WantedGame>,
        by: Actor,
    ) -> BoxFuture<'_, Result<AddedGames, SourceError>>;
}

/// A server without a library, for tests and the list of routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSources;

impl Sources for NoSources {
    fn place(&self) -> LibraryPlace {
        LibraryPlace {
            directory: String::new(),
            uid: 0,
            gid: 0,
        }
    }

    fn sources(&self) -> BoxFuture<'_, Result<Vec<ListedSource>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn add(
        &self,
        _: LibrarySourceFields,
        _: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        Box::pin(async { Err(SourceError::Unavailable) })
    }

    fn change(
        &self,
        _: LibrarySourceId,
        _: LibrarySourceFields,
        _: Actor,
    ) -> BoxFuture<'_, Result<ListedSource, SourceError>> {
        Box::pin(async { Err(SourceError::Unavailable) })
    }

    fn remove(&self, _: LibrarySourceId, _: Actor) -> BoxFuture<'_, Result<(), SourceError>> {
        Box::pin(async { Err(SourceError::Unavailable) })
    }

    fn contents(
        &self,
        _: LibrarySourceId,
    ) -> BoxFuture<'_, Result<Option<SourceContents>, StoreError>> {
        Box::pin(async { Err(StoreError::Unavailable) })
    }

    fn add_games(
        &self,
        _: LibrarySourceId,
        _: String,
        _: Vec<WantedGame>,
        _: Actor,
    ) -> BoxFuture<'_, Result<AddedGames, SourceError>> {
        Box::pin(async { Err(SourceError::Unavailable) })
    }
}
