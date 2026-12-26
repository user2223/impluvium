// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Library administration. Answers are no-store.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_game::UnimportedVersion;
use super::catalog::CatalogGame;
use crate::enums::{LibraryBackend, LibraryOffline, SortOrder, StoreSort};

/// Query strings; defaults skip=0, limit=24 (cap 50), sort=default, order=desc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLibraryQuery {
    /// Case-insensitive name search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    /// Nonnegative decimal offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skip: Option<String>,
    /// Nonnegative decimal page size; zero is allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<String>,
    /// Default/newest use release date; recent uses import date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sort: Option<StoreSort>,
    /// Sort direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub order: Option<SortOrder>,
    /// Comma-separated version.none, metadata.featured, metadata.noCarousel, metadata.emptyDescription; unknown filters are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub filters: Option<String>,
}

impl AdminLibraryQuery {
    /// Parses ASCII digit paging strings, refusing signs, whitespace and numeric coercions.
    ///
    /// # Errors
    ///
    /// A paging value is not an unsigned 32-bit decimal integer.
    pub fn window(&self) -> Result<(u32, u32), std::num::ParseIntError> {
        let skip = super::paging_integer(self.skip.as_deref().unwrap_or("0"))?;
        let limit = super::paging_integer(self.limit.as_deref().unwrap_or("24"))?;
        Ok((skip, limit.min(50)))
    }
}

/// The source identity exposed by the library list, without options or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySummary {
    /// The source id.
    pub id: String,
    /// The source name shown in the library UI.
    pub name: String,
    /// The backend.
    pub backend: LibraryBackend,
}

/// A folder in which the server finds games. The answer does not look at the disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySource {
    /// The source id.
    pub id: String,
    /// The name.
    pub name: String,
    /// The folder, as an absolute path.
    pub folder: String,
    /// The number of its games.
    pub games: u32,
}

/// All sources, and what is needed to add one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySourceList {
    /// Sources are in this directory.
    pub library_dir: String,
    /// The user as which the server reads.
    pub uid: u32,
    /// The group as which the server reads.
    pub gid: u32,
    /// Ordered by name.
    pub sources: Vec<LibrarySource>,
}

/// A new source. The folder of a removed source brings that one back with its games.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySourceCreate {
    /// The name.
    pub name: String,
    /// An absolute path in the library directory.
    pub folder: String,
}

/// A source with a new name, or whose games have moved to another folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySourcePatch {
    /// The existing source id.
    pub id: String,
    /// The name.
    pub name: String,
    /// An absolute path in the library directory.
    pub folder: String,
}

/// What has the folder already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LibraryFolderUse {
    /// Another source.
    Source,
    /// A source that was removed.
    RemovedSource,
    /// The folder, or one above it, is a game.
    Game,
    /// A game of this source would be where the named source is.
    InnerSource,
}

/// The saved source, or the reason why the folder cannot be one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LibrarySourceSaved {
    /// The change is in effect.
    Saved {
        /// The source as it is now.
        source: LibrarySource,
    },
    /// Nothing was changed.
    InUse {
        /// What has the folder.
        by: LibraryFolderUse,
        /// Its name.
        name: String,
    },
}

/// Whether the folder of a source can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LibrarySourceState {
    /// It was read.
    Ready,
    /// It holds no folder, although the source has games. Its drive may not be mounted.
    Empty,
    /// It does not exist.
    NotFound,
    /// The server may not read it, or reading failed.
    NotReadable,
    /// The drive does not answer.
    NoAnswer,
    /// It is not in the library directory, or a link leads to it.
    Outside,
}

/// A folder that is no game at the moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    /// The name of the folder.
    pub folder: String,
    /// The name of the removed game, or one made from the folder.
    pub name: String,
    /// Whether it belongs to a game that was removed.
    pub removed: bool,
}

/// A game whose folder is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryMissingGame {
    /// The game id.
    pub id: String,
    /// The name of the game.
    pub name: String,
    /// The name of the folder.
    pub folder: String,
}

/// What a source holds right now. Except for the state it is empty unless the state is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySourceFolders {
    /// Whether the folder can be read.
    pub state: LibrarySourceState,
    /// Ordered by folder.
    pub folders: Vec<LibraryFolder>,
    /// Games without their folder.
    pub missing: Vec<LibraryMissingGame>,
    /// The number of files, links and other entries that cannot be games.
    pub skipped: u32,
    /// The names of all games of all sources.
    pub names: Vec<String>,
}

/// A folder that becomes a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryGameAdd {
    /// The name of the folder.
    pub folder: String,
    /// The name of the game. A game that was removed keeps the name it had.
    pub name: String,
}

/// Folders of a source that become games, all or none of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryGamesAdd {
    /// The folder that the source had when these were chosen.
    pub folder: String,
    /// The folders in it.
    pub games: Vec<LibraryGameAdd>,
}

/// What became of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LibraryFolderOutcome {
    /// It is a new game.
    Added,
    /// The removed game of this folder is back.
    Restored,
    /// It was a game already.
    AlreadyThere,
    /// The source has no such folder.
    NotFound,
}

/// The outcome for each folder, or the reason why nothing was added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum LibraryGamesAdded {
    /// The games are there.
    Added {
        /// In the order of the request.
        outcomes: Vec<LibraryFolderOutcome>,
    },
    /// The source has another folder by now.
    SourceChanged,
}

/// Only the version path selected by the library list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryVersionPath {
    /// The path, always present and nullable.
    pub version_path: Option<String>,
}

/// Only the depot fields selected by the library list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDepotVersion {
    /// The depot version id.
    pub id: String,
    /// The version name.
    pub version_name: String,
}

/// The scalar game and exactly the loaded library list relations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLibraryGame {
    /// The scalar game, flattened.
    #[serde(flatten)]
    pub game: CatalogGame,
    /// Only the source identity; options are exclusive to source routes.
    pub library: LibrarySummary,
    /// Selected version paths.
    pub versions: Vec<LibraryVersionPath>,
    /// Selected depot versions.
    pub unimported_game_versions: Vec<LibraryDepotVersion>,
}

/// The status of a reachable library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryOnlineStatus {
    /// Whether no version is imported.
    pub no_versions: bool,
    /// Versions awaiting import.
    pub unimported_versions: Vec<UnimportedVersion>,
}

/// A literal offline status or the online status object, without a wrapper tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum AdminLibraryStatus {
    /// The exact string offline.
    Offline(LibraryOffline),
    /// A reachable library.
    Online(LibraryOnlineStatus),
}

/// One game and its computed status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLibraryEntry {
    /// The loaded game.
    pub game: AdminLibraryGame,
    /// Offline or the status object.
    pub status: AdminLibraryStatus,
}

/// Paged results and the total matching count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLibraryResponse {
    /// The requested page.
    pub results: Vec<AdminLibraryEntry>,
    /// Total matches.
    pub count: u32,
}

/// Paths awaiting import, keyed by library id.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLibrariesResponse {
    /// Unimported library paths excluding running imports.
    pub unimported_games: BTreeMap<String, Vec<String>>,
    /// Whether any sources are configured.
    pub has_libraries: bool,
}

redacted_debug!(AdminLibrariesResponse, shown: [has_libraries], hidden: [unimported_games]);
