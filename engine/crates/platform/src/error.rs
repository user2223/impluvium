// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Normalized platform failures.

use std::{fmt, io};

/// A failure class callers can use independently of the underlying platform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    Busy,
    DiskFull,
    IdentityChanged,
    MultipleLinks,
    NotAvailable,
    InvalidInput,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    CrossDevice,
    Interrupted,
    Io,
}

impl ErrorKind {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::AlreadyExists => "already_exists",
            Self::Busy => "busy",
            Self::DiskFull => "disk_full",
            Self::IdentityChanged => "identity_changed",
            Self::MultipleLinks => "multiple_links",
            Self::NotAvailable => "not_available",
            Self::InvalidInput => "invalid_input",
            Self::NotADirectory => "not_a_directory",
            Self::IsADirectory => "is_a_directory",
            Self::DirectoryNotEmpty => "directory_not_empty",
            Self::CrossDevice => "cross_device",
            Self::Interrupted => "interrupted",
            Self::Io => "io",
        }
    }
}

/// A normalized failure with its underlying I/O error, when available.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    source: Option<io::Error>,
}

impl Error {
    pub const fn new(kind: ErrorKind) -> Self {
        Self { kind, source: None }
    }

    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Preserve the source when an operation has more context than its I/O kind.
    pub fn from_io(kind: ErrorKind, source: io::Error) -> Self {
        Self {
            kind,
            source: Some(source),
        }
    }
}

impl From<io::Error> for Error {
    fn from(source: io::Error) -> Self {
        let kind = match source.kind() {
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
            io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy => ErrorKind::Busy,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ErrorKind::DiskFull,
            io::ErrorKind::Unsupported => ErrorKind::NotAvailable,
            io::ErrorKind::InvalidInput => ErrorKind::InvalidInput,
            io::ErrorKind::NotADirectory => ErrorKind::NotADirectory,
            io::ErrorKind::IsADirectory => ErrorKind::IsADirectory,
            io::ErrorKind::DirectoryNotEmpty => ErrorKind::DirectoryNotEmpty,
            io::ErrorKind::CrossesDevices => ErrorKind::CrossDevice,
            io::ErrorKind::Interrupted => ErrorKind::Interrupted,
            _ => ErrorKind::Io,
        };
        Self::from_io(kind, source)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.kind.code())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|error| error as &(dyn std::error::Error + 'static))
    }
}
