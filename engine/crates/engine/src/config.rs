// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Local configuration without credentials.

use std::num::NonZeroU32;

use impluvium_platform::tree::{EntryName, Tree};
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    state::{LocalRecord, Store},
};

pub const FILE_NAME: &str = "config.json";

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub downloads: Downloads,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Downloads {
    pub concurrent_requests: NonZeroU32,
    pub buffer_mib: NonZeroU32,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            concurrent_requests: NonZeroU32::new(4).unwrap_or(NonZeroU32::MIN),
            buffer_mib: NonZeroU32::new(256).unwrap_or(NonZeroU32::MIN),
        }
    }
}

impl LocalRecord for Config {}

impl Config {
    /// Read under the caller's configuration lock. A missing file uses the
    /// neutral defaults. Release the lock after obtaining this snapshot.
    pub fn read<T: Tree>(store: &Store<'_, T>, dir: &T::Dir) -> Result<Self> {
        Ok(store
            .read(dir, &EntryName::new(FILE_NAME)?)?
            .unwrap_or_default())
    }

    pub fn write<T: Tree>(&self, store: &Store<'_, T>, dir: &T::Dir) -> Result<()> {
        store.write(dir, &EntryName::new(FILE_NAME)?, self)
    }
}
