// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings updates and the store preview's sample game. These settings contain no credentials.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::admin_game::AdminUploadFile;
use super::catalog::CatalogGame;
use super::server::{GeneralSettings, StoreSettings};

/// Optional sections; each present section requires all of its fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminSettingsPatch {
    /// Store settings; absence leaves them unchanged, null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub store: Option<StoreSettings>,
    /// General settings; logo null clears the logo, a missing logo within this section is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub general_settings: Option<GeneralSettings>,
}

/// The first scalar game, or null when the catalog is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminSettingsDummyData {
    /// Always present, with no relations loaded.
    pub game: Option<CatalogGame>,
}

/// Multipart descriptor, never JSON. File part names are arbitrary; the first file is used
/// and later files are ignored. At least one file with a nonempty filename is required.
/// Total multipart bytes including framing are limited to 32 MiB. Text parts are ignored.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
pub struct AdminSettingsLogoForm {
    /// File parts in wire order, preserving repeated names.
    pub files: Vec<AdminUploadFile>,
}

/// The publicly readable uploaded logo object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminSettingsLogo {
    /// The object id; uploading alone does not update settings.
    pub id: String,
}
