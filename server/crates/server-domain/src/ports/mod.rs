// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Ports to stored records. The database adapter implements them; callers see
//! typed records and never a connection or SQL.

use core::fmt;
use std::error::Error;

pub mod accounts;
pub mod catalog;
pub mod collections;
pub mod games;
pub mod instance;
pub mod invitations;
pub mod jobs;
pub mod library;
pub mod news;
pub mod objects;
pub mod purge;
pub mod sources;

/// Microseconds since the Unix epoch.
pub type UnixMicros = i64;

/// Why an operation on stored records failed. No variant carries input, stored
/// values or a driver message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// The database could not be reached or did not answer in time.
    Unavailable,
    /// Another record already uses the key.
    Duplicate,
    /// A referenced record does not exist.
    MissingReference,
    /// A value breaks a rule of the record.
    InvalidValue,
    /// A concurrent change got in the way. Nothing was applied, and the whole
    /// operation can be tried again.
    Conflict,
    /// The connection ended while committing. The changes may or may not have
    /// been applied, so read the records again before retrying.
    OutcomeUnknown,
    /// Any other failure, including stored data this version does not understand.
    Failed,
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "the database is not available",
            Self::Duplicate => "another record already uses this key",
            Self::MissingReference => "a referenced record does not exist",
            Self::InvalidValue => "a value is not allowed for this record",
            Self::Conflict => "a concurrent change prevented this one",
            Self::OutcomeUnknown => "it is unknown whether the change was applied",
            Self::Failed => "the database operation failed",
        })
    }
}

impl Error for StoreError {}
