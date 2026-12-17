// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Bounded chunk acquisition for the transfer pipeline.

use std::{future::Future, pin::Pin, time::Duration};

use impluvium_protocol::{hash::Algorithm, ids::ManifestId};

use crate::operation::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkRequest {
    pub manifest_id: ManifestId,
    pub chunk_id: [u8; 32],
    pub algorithm: Algorithm,
    /// Expected length from the validated manifest and maximum buffered payload.
    pub length: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryReason {
    Connection,
    ConnectTimeout,
    HeaderTimeout,
    IdleTimeout,
    AdmissionTimeout,
    RenewalTimeout,
    LengthMismatch,
    RateLimited,
    ServerStarting,
    Unavailable,
    InvalidResponse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermanentReason {
    InvalidRequest,
    InvalidResponse,
    AccessDenied,
    RedirectDenied,
    TrustUnavailable,
    TrustRejected,
    InstanceMismatch,
    ContentKeyChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceError {
    Retryable {
        reason: RetryReason,
        delay: Option<Duration>,
    },
    CredentialRenewalNeeded,
    TicketRenewalNeeded,
    ReopenDownload,
    LibraryChanged,
    NotFound,
    Permanent(PermanentReason),
    Cancelled,
}

pub type Fetch<'a> = Pin<Box<dyn Future<Output = Result<Vec<u8>, SourceError>> + Send + 'a>>;

/// Acquire one complete chunk. Implementations bound the buffered payload by
/// `request.length` and return exactly that many bytes on success. A pending
/// fetch must observe cancellation, including during connection and body reads.
/// The caller checks the content hash before using the bytes.
pub trait Source: Send + Sync {
    fn fetch<'a>(&'a self, request: ChunkRequest, cancel: &'a CancellationToken) -> Fetch<'a>;
}
