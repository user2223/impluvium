// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! On-disk formats that this build can back up and recover.

use sqlx::PgConnection;

use super::StartError;
use crate::object_store::{OBJECTS_DIR, TRASH_DIR};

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

const BASELINE: MigrationStamp = MigrationStamp {
    version: 1,
    checksum: "7c069c56048c23079521bd296d87ba8f07bde13b97805948a60935ca2792711218a6511937faa3e399eea7e505b943f0",
};

pub(crate) const DOMAIN_BASELINE: Format = Format {
    migrations: &[BASELINE],
    layout_version: 1,
    journal_format: 0,
    predecessor_version: "0.1.0-dev.1",
    // Managed content trees must be registered before their first use.
    roots: &[],
    recovery: Some(Recovery::NoJournal),
};

/// Adds the confirmations of permanent deletion. DATA is laid out as before.
const PURGE_CONFIRMATIONS: Format = Format {
    migrations: &[
        BASELINE,
        MigrationStamp {
            version: 2,
            checksum: "2dcb119029e9029bf4a03eb5f59f3f3caddfc57f94716cf851fa6d144c8ba17c417879be603f7a13a4bc98671252cc35",
        },
    ],
    ..DOMAIN_BASELINE
};

/// Adds the files of stored objects.
const OBJECT_FILES: Format = Format {
    migrations: &[
        BASELINE,
        PURGE_CONFIRMATIONS.migrations[1],
        MigrationStamp {
            version: 3,
            checksum: "8c4bc49f4e7b5ead021b0ff3de95916ada12ae39548147ed32ed61a65e1c01f79e1063c967cbf1274a11653d58ec839a",
        },
    ],
    roots: &[OBJECTS_DIR],
    ..DOMAIN_BASELINE
};

/// Adds the trash for unused objects.
const OBJECT_TRASH: Format = Format {
    migrations: &[
        BASELINE,
        PURGE_CONFIRMATIONS.migrations[1],
        OBJECT_FILES.migrations[2],
        MigrationStamp {
            version: 4,
            checksum: "ec9b82971f2202d9ab51a9f25364ee1369606ca05904c4d022aabd320d9293df425437dfbf4cbafc77632b19250e34cd",
        },
    ],
    roots: &[OBJECTS_DIR, TRASH_DIR],
    ..DOMAIN_BASELINE
};

/// Adds the background jobs.
const JOBS: Format = Format {
    migrations: &[
        BASELINE,
        PURGE_CONFIRMATIONS.migrations[1],
        OBJECT_FILES.migrations[2],
        OBJECT_TRASH.migrations[3],
        MigrationStamp {
            version: 5,
            checksum: "5e135875aadbb4a14e87f424196e89389c019ad50b76e5fcaafd940653ef587506ef8597a27856db12420459abc45033",
        },
    ],
    ..OBJECT_TRASH
};

/// Gives invitations their final form.
const INVITATIONS: Format = Format {
    migrations: &[
        BASELINE,
        PURGE_CONFIRMATIONS.migrations[1],
        OBJECT_FILES.migrations[2],
        OBJECT_TRASH.migrations[3],
        JOBS.migrations[4],
        MigrationStamp {
            version: 6,
            checksum: "8e6feb9d577589d1c575518b3260282503a5292652a42e08d528bd009f9bf9df7f0468b56d6d80ffb190d6a4edf532ce",
        },
    ],
    ..OBJECT_TRASH
};

/// Gives every folder at most one source.
const SOURCE_FOLDERS: Format = Format {
    migrations: &[
        BASELINE,
        PURGE_CONFIRMATIONS.migrations[1],
        OBJECT_FILES.migrations[2],
        OBJECT_TRASH.migrations[3],
        JOBS.migrations[4],
        INVITATIONS.migrations[5],
        MigrationStamp {
            version: 7,
            checksum: "db6c91f295c4cf2f2adda0b6534493db68a6d4bcb0592c516f66b243bd04fd119da302d46f0261244e81093a87bdf337",
        },
    ],
    ..OBJECT_TRASH
};

const FORMATS: &[Format] = &[
    DOMAIN_BASELINE,
    PURGE_CONFIRMATIONS,
    OBJECT_FILES,
    OBJECT_TRASH,
    JOBS,
    INVITATIONS,
    SOURCE_FOLDERS,
];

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
    fn every_step_from_the_current_baseline_is_a_supported_format() {
        let history: Vec<(i64, &[u8])> = MIGRATOR
            .migrations
            .iter()
            .map(|migration| (migration.version, migration.checksum.as_ref()))
            .collect();
        for applied in 1..=history.len() {
            let format = select(history[..applied].iter().copied(), LAYOUT_VERSION)
                .expect("the state is registered");
            assert_eq!(format.migrations.len(), applied);
        }
        assert!(select(history[1..].iter().copied(), LAYOUT_VERSION).is_err());
        let current = &MIGRATOR.migrations[0];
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
