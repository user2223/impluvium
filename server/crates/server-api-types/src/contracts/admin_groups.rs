// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Group scalar records and the distinct loaded relation projections.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_game::AdminAgeRatingInput;
use crate::enums::AgeRatingOrganization;
use crate::time::Timestamp;

/// An opaque group id in a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGroupParams {
    /// The nonempty id.
    pub id: String,
}

impl AdminGroupParams {
    /// Checks the path before storage access.
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty()
    }
}

/// The complete scalar group record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroup {
    /// The group id.
    pub id: String,
    /// The unique name.
    pub name: String,
    /// The description.
    pub description: String,
    /// Creation time.
    pub created_at: Timestamp,
    /// Last update time.
    pub updated_at: Timestamp,
}

/// Creation and PATCH both require a name; this is not a partial scalar patch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGroupWrite {
    /// Between two and fifty characters.
    pub name: String,
    /// Missing means the empty string; explicit null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub description: Option<String>,
}

impl AdminGroupWrite {
    /// Checks the inherited name bounds.
    pub fn is_valid(&self) -> bool {
        (2..=50).contains(&self.name.encode_utf16().count())
    }
}

/// Selected relation counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroupCounts {
    /// Members.
    pub users: u32,
    /// Banned rating pairs.
    pub banned_age_ratings: u32,
}

/// One list entry, with no member or rating records loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGroupListEntry {
    /// Scalar columns.
    #[serde(flatten)]
    pub group: AdminGroup,
    /// Counts selected by Prisma.
    #[serde(rename = "_count")]
    pub count: AdminGroupCounts,
}

/// Bare array ordered by name ascending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGroups(pub Vec<AdminGroupListEntry>);

/// Exactly the selected member fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroupUser {
    /// The account id.
    pub id: String,
    /// The login name.
    pub username: String,
    /// The display name.
    pub display_name: String,
}

/// A stored banned rating; this is not a game's age rating record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminBannedRating {
    /// The rating record id.
    pub id: String,
    /// The organization.
    pub organization: AgeRatingOrganization,
    /// The organization-specific rating.
    pub rating: String,
    /// The owning group.
    pub user_group_id: String,
}

/// A detail answer with both loaded relations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroupDetail {
    /// Scalar columns.
    #[serde(flatten)]
    pub group: AdminGroup,
    /// Selected members.
    pub users: Vec<AdminGroupUser>,
    /// Banned rating records.
    pub banned_age_ratings: Vec<AdminBannedRating>,
}

/// Replaces all members, including clearing the set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroupMembersPatch {
    /// The complete member id set.
    pub user_ids: Vec<String>,
}

/// The 200 branch after replacing members; a concurrent deletion instead returns 204.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminGroupMembers {
    /// Scalar columns.
    #[serde(flatten)]
    pub group: AdminGroup,
    /// Selected members only; ratings are not loaded.
    pub users: Vec<AdminGroupUser>,
}

/// Replaces the banned organization/rating pairs transactionally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminGroupRatingsPatch {
    /// Complete set; validate each organization's rating vocabulary.
    pub banned_ratings: Vec<AdminAgeRatingInput>,
}

/// The bare stored rating array after replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminBannedRatings(pub Vec<AdminBannedRating>);
