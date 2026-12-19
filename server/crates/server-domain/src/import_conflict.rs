// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Conflicts that keep affected content unpublished during import.
//!
//! Protected import storage retains original keys, associations, list elements
//! with their positions and available files. It records missing parts explicitly
//! and binds the retained material to the inspected source with a hash. Public
//! reports carry bounded summaries. Product foreign keys require verified
//! objects, and garbage collection works from product rows.

/// A reason to quarantine source material for review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportConflict {
    MissingObjectFile,
    MissingObjectSidecar,
    ConflictingObjectMetadata,
    InvalidId,
    MissingReference,
    HistoryLengthMismatch,
    ChecksumMismatch,
    UsernameNormalizationCollision,
}
