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
    NoJournal,
}

impl Recovery {
    pub(crate) async fn run(self, _conn: &mut PgConnection) -> Result<(), StartError> {
        match self {
            // This schema has no file journal or recoverable file operations.
            Self::NoJournal => Ok(()),
        }
    }
}

const REPLACED_BASELINES: &[MigrationStamp] = &[
    MigrationStamp {
        version: 1,
        checksum: "8c83cd30a0b5696ece31e83094d6cdb67b12f8d285922735814025fcf3261b0f0ea8d109c22f5b08ad5739cf86fc3f45",
    },
    MigrationStamp {
        version: 1,
        checksum: "0e42c1f571cdc902b12581eec22a9d0bb33f69f4696590a86c90a0854d1436ded15e4ee40d4d897bacd80460d27247ef",
    },
    MigrationStamp {
        version: 1,
        checksum: "62352bedbfa82934810137513d50c633330ac869839627347204e80737f638faecee5b05bcb4418b462ce6381af5036a",
    },
];

pub(crate) const DOMAIN_BASELINE: Format = Format {
    migrations: &[MigrationStamp {
        version: 1,
        checksum: "7c069c56048c23079521bd296d87ba8f07bde13b97805948a60935ca2792711218a6511937faa3e399eea7e505b943f0",
    }],
    layout_version: 1,
    journal_format: 0,
    predecessor_version: "0.1.0-dev.1",
    // Managed content trees must be registered before their first use.
    roots: &[],
    recovery: Some(Recovery::NoJournal),
};

const FORMATS: &[Format] = &[DOMAIN_BASELINE];

pub(super) fn is_replaced_baseline(version: i64, checksum: &[u8]) -> bool {
    let checksum = hex(checksum);
    REPLACED_BASELINES
        .iter()
        .any(|stamp| stamp.version == version && stamp.checksum == checksum)
}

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

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha384};

    use super::*;
    use crate::MIGRATOR;
    use crate::instance::LAYOUT_VERSION;

    #[test]
    fn only_the_current_baseline_is_a_supported_format() {
        let current = &MIGRATOR.migrations[0];
        let format = select(
            [(current.version, current.checksum.as_ref())].into_iter(),
            LAYOUT_VERSION,
        )
        .expect("the embedded baseline is registered");
        assert_eq!(
            format.migrations[0].checksum,
            hex(current.checksum.as_ref())
        );
        for baseline in [
            &include_bytes!("../../tests/fixtures/replaced/0001_baseline.sql")[..],
            &include_bytes!("../../tests/fixtures/replaced/domain/0001_baseline.sql")[..],
        ] {
            let previous = Sha384::digest(baseline);
            assert!(is_replaced_baseline(current.version, &previous[..]));
            assert!(
                select(
                    [(current.version, &previous[..])].into_iter(),
                    LAYOUT_VERSION
                )
                .is_err()
            );
        }
    }
}
