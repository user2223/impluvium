// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! On-disk formats that this build can back up and recover.

use sqlx::PgConnection;

use super::StartError;

#[derive(Clone, Copy, Debug)]
pub(crate) struct MigrationStamp {
    pub version: i64,
    pub checksum: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    pub migrations: &'static [MigrationStamp],
    pub layout_version: i32,
    /// Journal encoding implied by this migration history and layout. Zero means no journal.
    pub journal_format: u32,
    /// Product version that can open a restore of this format.
    pub predecessor_version: &'static str,
    /// Required, top-level DATA directories owned by this format.
    pub roots: &'static [&'static str],
    pub recovery: Option<Recovery>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Recovery {
    Infrastructure,
}

impl Recovery {
    pub(crate) async fn run(self, _conn: &mut PgConnection) -> Result<(), StartError> {
        match self {
            // This schema has no file journal or recoverable file operations.
            Self::Infrastructure => Ok(()),
        }
    }
}

pub(crate) const INFRASTRUCTURE: Format = Format {
    migrations: &[MigrationStamp {
        version: 1,
        checksum: "8c83cd30a0b5696ece31e83094d6cdb67b12f8d285922735814025fcf3261b0f0ea8d109c22f5b08ad5739cf86fc3f45",
    }],
    layout_version: 1,
    journal_format: 0,
    predecessor_version: "0.1.0-dev.1",
    roots: &[],
    recovery: Some(Recovery::Infrastructure),
};

const FORMATS: &[Format] = &[INFRASTRUCTURE];

pub(crate) fn select<'a>(
    migrations: impl ExactSizeIterator<Item = (i64, &'a [u8])> + Clone,
    layout: i32,
) -> Result<&'static Format, StartError> {
    FORMATS
        .iter()
        .find(|format| {
            format.layout_version == layout
                && format.migrations.len() == migrations.len()
                && format.migrations.iter().zip(migrations.clone()).all(
                    |(stamp, (version, checksum))| {
                        stamp.version == version && stamp.checksum == hex(checksum)
                    },
                )
        })
        .ok_or(StartError::UnsupportedFormat)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    result
}
