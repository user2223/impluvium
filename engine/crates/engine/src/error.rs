// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::fmt;

use impluvium_platform::error::ErrorKind;
use impluvium_protocol::decode::{Diagnostic, Reason};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    Platform(impluvium_platform::error::Error),
    Protocol(Diagnostic),
    InvalidMetadata(&'static str),
    UnsupportedFormat(u32),
    SizeLimit,
    BindingMismatch,
    GameAlreadyOwned,
    StaleRevision,
    RevisionConflict,
    ManifestChanged,
    ChangeDeferred,
    ChangeInterrupted,
    NoPendingChange,
    EpochOverflow,
    Cancelled,
    BlockingQueueFull,
    TaskFailed,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Platform(error) => error.kind().code(),
            Self::Protocol(error) => match error.reason {
                Reason::unsupported_symlink | Reason::windows_symlink => "unsupported_symlink",
                _ => "invalid_envelope",
            },
            Self::InvalidMetadata(_) => "invalid_metadata",
            Self::UnsupportedFormat(_) => "unsupported_format",
            Self::SizeLimit => "size_limit",
            Self::BindingMismatch => "binding_mismatch",
            Self::GameAlreadyOwned => "game_already_owned",
            Self::StaleRevision => "stale_revision",
            Self::RevisionConflict => "revision_conflict",
            Self::ManifestChanged => "manifest_changed_for_version",
            Self::ChangeDeferred => "change_deferred",
            Self::ChangeInterrupted => "change_interrupted",
            Self::NoPendingChange => "no_pending_change",
            Self::EpochOverflow => "epoch_overflow",
            Self::Cancelled => "cancelled",
            Self::BlockingQueueFull => "blocking_queue_full",
            Self::TaskFailed => "task_failed",
        }
    }

    pub(crate) fn is_platform(&self, kind: ErrorKind) -> bool {
        matches!(self, Self::Platform(error) if error.kind() == kind)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            Self::InvalidMetadata(detail) => write!(f, " ({detail})"),
            Self::UnsupportedFormat(version) => write!(f, " ({version})"),
            Self::Protocol(error) => write!(f, " ({:?} at {})", error.reason, error.field),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Platform(error) => Some(error),
            _ => None,
        }
    }
}

impl From<impluvium_platform::error::Error> for Error {
    fn from(error: impluvium_platform::error::Error) -> Self {
        Self::Platform(error)
    }
}

impl From<Diagnostic> for Error {
    fn from(error: Diagnostic) -> Self {
        Self::Protocol(error)
    }
}
