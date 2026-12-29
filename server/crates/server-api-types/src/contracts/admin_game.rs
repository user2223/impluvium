// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Games as an administrator edits them, and the versions that wait for their pages.
//! Multipart types describe parts, never a JSON body; file field names are arbitrary.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::catalog::GameAgeRating;
use super::object::{BinaryUpload, ObjectReference};
use crate::enums::{AgeRatingOrganization, Platform, UnimportedVersionKind};
use crate::time::{Day, Timestamp};
use crate::tri::Tri;

/// Everything about a game that an administrator edits, and where it lies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGame {
    /// The game id.
    pub id: String,
    /// The name of the game.
    pub name: String,
    /// One line about the game, possibly empty.
    pub short_description: String,
    /// Markdown, possibly empty.
    pub description: String,
    /// The day on which it was released, always present and nullable.
    pub released: Option<Day>,
    /// Whether the store recommends it.
    pub featured: bool,
    /// The picture for the lists, always present and nullable.
    pub cover: Option<ObjectReference>,
    /// The picture behind the name, always present and nullable.
    pub banner: Option<ObjectReference>,
    /// The other pictures in their order.
    pub images: Vec<ObjectReference>,
    /// The id of its source.
    pub source_id: String,
    /// The name of its source.
    pub source_name: String,
    /// The folder of the game in its source.
    pub folder: String,
    /// When it was added.
    pub added: Timestamp,
}

/// What to change about a game. A field that is not there stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGamePatch {
    /// The name, one line of 1 to 200 characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub name: Option<String>,
    /// One line of up to 300 characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub short_description: Option<String>,
    /// Markdown of up to 100,000 characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub description: Option<String>,
    /// The day of the release as `YYYY-MM-DD`, or null for none.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub released: Tri<String>,
    /// Whether the store recommends it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub featured: Option<bool>,
    /// An uploaded picture for the lists, or null for none.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub cover: Tri<ObjectReference>,
    /// An uploaded picture to go behind the name, or null for none.
    #[serde(default, skip_serializing_if = "Tri::is_missing")]
    #[ts(optional = nullable)]
    pub banner: Tri<ObjectReference>,
    /// All other pictures in their order, at most 20.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub images: Option<Vec<ObjectReference>>,
}

/// An uploaded picture. It is shown once a game names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGameImage {
    /// The id for the game.
    pub id: ObjectReference,
}

/// A validated organization/rating pair; the handler also checks the rating vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminAgeRatingInput {
    /// The organization.
    pub organization: AgeRatingOrganization,
    /// An organization-specific rating.
    pub rating: String,
}

/// Replaces all age ratings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminAgeRatingsPatch {
    /// The complete set, possibly empty.
    pub age_ratings: Vec<AdminAgeRatingInput>,
}

/// The bare array after replacing the ratings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminAgeRatings(pub Vec<GameAgeRating>);

/// Replaces all game tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGameTagsPatch {
    /// The complete set of tag ids.
    pub tags: Vec<String>,
}

/// The requested version order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminVersionOrder {
    /// Version ids in the desired order.
    pub versions: Vec<String>,
}

/// The version ids actually reordered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminVersionIds(pub Vec<String>);

/// A version deletion request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminVersionDelete {
    /// The version id, scoped to the path game by the handler.
    pub version: String,
}

/// One multipart file part, in wire order; names may repeat. This is a descriptor,
/// never a JSON encoding. The upload helper identifies files by a nonempty filename.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
pub struct AdminUploadFile {
    /// The actual form field name, when present; arbitrary names are accepted.
    #[ts(optional)]
    pub name: Option<String>,
    /// The nonempty filename supplied by the form.
    pub filename: String,
    /// The raw file content, redacted by BinaryUpload.
    pub content: BinaryUpload,
}

/// Only the fields selected for the version picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminLaunchSummary {
    /// The launch id.
    pub launch_id: String,
    /// The launch command.
    pub command: String,
    /// The launch name.
    pub name: String,
    /// The target platform.
    pub platform: Platform,
}

/// The version picker projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminVersionSummary {
    /// The version id.
    pub version_id: String,
    /// The display name, always present and nullable.
    pub display_name: Option<String>,
    /// The source path, always present and nullable.
    pub version_path: Option<String>,
    /// The launch choices.
    pub launches: Vec<AdminLaunchSummary>,
}

/// The bare version picker array, without a prescribed order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminVersionList(pub Vec<AdminVersionSummary>);

/// A local path or depot version awaiting import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UnimportedVersion {
    /// Where the version comes from.
    #[serde(rename = "type")]
    pub kind: UnimportedVersionKind,
    /// The display name.
    pub name: String,
    /// The local path or depot id.
    pub identifier: String,
}
