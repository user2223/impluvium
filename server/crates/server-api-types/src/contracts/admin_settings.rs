// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Changes to the settings of the server. They contain no credentials.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::server::GeneralSettings;

/// Sections to change. An absent section stays as it is, and a present one needs all of its fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminSettingsPatch {
    /// The name and the logo. Without a logo the server shows the one of the product.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::non_null_option"
    )]
    #[ts(optional)]
    pub general_settings: Option<GeneralSettings>,
}

/// An uploaded picture. The server shows it once the settings name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminSettingsLogo {
    /// The id for the settings.
    pub id: String,
}
