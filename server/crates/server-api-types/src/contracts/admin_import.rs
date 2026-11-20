// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Import preparation and task submission. File paths are relative to a configured library.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_game::UnimportedVersion;
use super::admin_library::LibrarySummary;
use super::admin_system::AdminGameSearchHit;
use crate::enums::{GameType, Platform, UnimportedVersionKind};

/// One unimported path with its source identity, without options or filesystem statistics.
#[derive(Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AdminImportGameEntry {
    /// The unimported relative path.
    pub game: String,
    /// Only the source id, name and backend.
    pub library: LibrarySummary,
}

redacted_debug!(AdminImportGameEntry, shown: [library], hidden: [game]);

/// Paths not imported and not currently being imported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportGames {
    /// Flattened across configured libraries.
    pub unimported_games: Vec<AdminImportGameEntry>,
}

/// Optional provider selection; provider ids are extensible strings, not MetadataSource values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportMetadata {
    /// Provider's game id.
    pub id: String,
    /// Registered provider id.
    pub source_id: String,
    /// The chosen name.
    pub name: String,
}

/// Creates an import task with or without metadata.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportGame {
    /// Library id.
    pub library: String,
    /// Nonempty relative game path; validated against the provider.
    pub path: String,
    /// Content type.
    #[serde(rename = "type")]
    pub kind: GameType,
    /// Omit for manual metadata; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub metadata: Option<AdminImportMetadata>,
}

redacted_debug!(AdminImportGame, shown: [library, kind, metadata], hidden: [path]);

/// A task created by a game, version or mass version import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportTask {
    /// Task id; no import has completed when this answer is sent.
    pub task_id: String,
}

/// Metadata search requires nonempty text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminImportSearchQuery {
    /// Nonempty search text.
    pub q: String,
}

impl AdminImportSearchQuery {
    /// Mirrors the handler's required search check.
    pub fn is_valid(&self) -> bool {
        !self.q.is_empty()
    }
}

/// A provider search hit with its fuzzy score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportSearchHit {
    /// Shared search fields.
    #[serde(flatten)]
    pub game: AdminGameSearchHit,
    /// Provider id.
    pub source_id: String,
    /// Provider display name.
    pub source_name: String,
    /// Similarity score, descending in the answer.
    pub fuzzy: f64,
}

/// Bare metadata search array; no successful provider results yields 404.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AdminImportSearchResults(pub Vec<AdminImportSearchHit>);

/// A game with nonempty importable versions. Offline games are filtered out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminMassVersionGame {
    /// Game id.
    pub id: String,
    /// Display name mapped from mName.
    pub name: String,
    /// Icon mapped from mIconObjectId.
    pub icon: String,
    /// Always present after the handler's filter.
    pub versions: Vec<UnimportedVersion>,
}

/// Bare mass import preparation array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminMassVersionGames(pub Vec<AdminMassVersionGame>);

/// One mass import selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminMassVersionInput {
    /// Game id.
    pub id: String,
    /// Chosen local path or depot id.
    pub version: UnimportedVersion,
    /// Optional display name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// Defaults to false.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub setup_mode: Option<bool>,
}

/// Starts one task for all selected versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminMassVersionImport {
    /// Versions in execution order; an empty array is accepted.
    pub versions: Vec<AdminMassVersionInput>,
}

/// Required game id in the version preparation query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminImportVersionQuery {
    /// Nonempty game id.
    pub id: String,
}

impl AdminImportVersionQuery {
    /// Checks before looking up the game.
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty()
    }
}

/// Versions and content type for one game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminImportVersions {
    /// Importable versions.
    pub versions: Vec<UnimportedVersion>,
    /// Game content type.
    #[serde(rename = "type")]
    pub kind: GameType,
}

/// One launch definition; command spelling is launch, unlike stored command columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportLaunch {
    /// Platform.
    pub platform: Platform,
    /// Display name.
    pub name: String,
    /// Executable/command.
    pub launch: String,
    /// Optional UMU id.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub umu_id: Option<String>,
    /// Optional emulator launch id.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub emulator_id: Option<String>,
    /// Optional emulator suggestions.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub suggestions: Option<Vec<String>>,
}

/// One setup command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminImportSetup {
    /// Platform.
    pub platform: Platform,
    /// Executable/command.
    pub launch: String,
}

/// Version import task options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminImportVersion {
    /// Game id.
    pub id: String,
    /// Chosen version.
    pub version: UnimportedVersion,
    /// Optional display name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// Launch commands.
    pub launches: Vec<AdminImportLaunch>,
    /// Setup commands.
    pub setups: Vec<AdminImportSetup>,
    /// Defaults to false.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub only_setup: Option<bool>,
    /// Defaults to false.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub delta: Option<bool>,
    /// Defaults to an empty array.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub required_content: Option<Vec<String>>,
}

/// Preload query: version is an identifier, not the version object used in submissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminVersionPreloadQuery {
    /// Game id.
    pub id: String,
    /// Version source.
    #[serde(rename = "type")]
    pub kind: UnimportedVersionKind,
    /// Local path or depot version id.
    pub version: String,
}

/// Executable discovery result, discriminated by type. No absent emulator fields on platform hits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AdminVersionGuess {
    /// A native executable.
    Platform {
        /// Relative filename.
        filename: String,
        /// Similarity score.
        #[serde(rename = "match")]
        score: f64,
        /// Platform.
        platform: Platform,
    },
    /// An emulator suggestion.
    Emulator {
        /// Relative filename.
        filename: String,
        /// Similarity score.
        #[serde(rename = "match")]
        score: f64,
        /// Platform.
        platform: Platform,
        /// Emulator launch id.
        #[serde(rename = "emulatorId")]
        emulator_id: String,
        /// Emulator icon.
        icon: String,
        /// Emulator game name.
        #[serde(rename = "gameName")]
        game_name: String,
        /// Emulator version name.
        #[serde(rename = "versionName")]
        version_name: String,
        /// Launch name.
        #[serde(rename = "launchName")]
        launch_name: String,
    },
}

/// Bare executable discovery result array.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AdminVersionPreload(pub Vec<AdminVersionGuess>);
