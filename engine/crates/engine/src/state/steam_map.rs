// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Local Steam mapping metadata.

use serde::{Deserialize, Serialize};

use super::{Identifier, LocalRecord};
use crate::{Error, Result};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamMap {
    pub entries: Vec<SteamMapping>,
}

impl LocalRecord for SteamMap {
    fn validate(&self) -> Result<()> {
        if self
            .entries
            .iter()
            .any(|entry| entry.app_id.is_some() == entry.shortcut_id.is_some())
        {
            return Err(Error::InvalidMetadata(
                "Steam mapping must have exactly one ID",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamMapping {
    pub instance: Identifier,
    pub game: Identifier,
    pub platform: SteamPlatform,
    pub app_id: Option<u32>,
    pub shortcut_id: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "os", rename_all = "snake_case", deny_unknown_fields)]
pub enum SteamPlatform {
    Linux { installation: LinuxInstallation },
    Windows { installation: WindowsInstallation },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxInstallation {
    Native,
    Flatpak,
    Snap,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowsInstallation {
    Native,
}
