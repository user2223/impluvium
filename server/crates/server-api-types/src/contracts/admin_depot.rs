// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Depot records and the JSON manifest submission, which carries no uploaded file bytes.
//! Chunks form a dictionary, matching depot clients and internal manifests; Nitro's literal
//! chunks.string validator is a bug. The 32 MiB JSON body limit bounds the dictionary.
//! Sizes and ranges use DecU64 strings. Inherited depot clients send JSON numbers; accepting
//! those numbers on input remains an open point for the later handler.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::dec64::DecU64;
use crate::enums::DepotManifestVersion;

/// A stored depot, including its authentication key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminDepot {
    /// The depot id.
    pub id: String,
    /// The endpoint, which may include credentials.
    pub endpoint: String,
    /// The depot authentication key.
    pub key: String,
}

redacted_debug!(AdminDepot, shown: [id], hidden: [endpoint, key]);

/// The bare depot array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminDepots(pub Vec<AdminDepot>);

/// Registers an endpoint; the server generates the key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminDepotCreate {
    /// The endpoint, possibly containing credentials.
    pub endpoint: String,
}

redacted_debug!(AdminDepotCreate, shown: [], hidden: [endpoint]);

/// A file range inside a chunk. Byte offsets and sizes use decimal strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DepotManifestFile {
    /// The relative filename.
    pub filename: String,
    /// Byte offset.
    pub start: DecU64,
    /// Byte length.
    pub length: DecU64,
    /// File permissions.
    pub permissions: u32,
}

/// One encrypted chunk.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DepotManifestChunk {
    /// The checksum.
    pub checksum: String,
    /// Exactly sixteen initialization bytes.
    pub iv: [u8; 16],
    /// File ranges.
    pub files: Vec<DepotManifestFile>,
}

redacted_debug!(DepotManifestChunk, shown: [checksum, files], hidden: [iv]);

/// The supported manifest format, with its encryption key redacted from Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DepotManifest {
    /// The exact version literal.
    pub version: DepotManifestVersion,
    /// Installed bytes.
    pub size: DecU64,
    /// Exactly sixteen encryption key bytes.
    pub key: [u8; 16],
    /// Chunks keyed by arbitrary identifiers, bounded by the complete JSON body limit.
    pub chunks: BTreeMap<String, DepotManifestChunk>,
}

redacted_debug!(DepotManifest, shown: [version, size, chunks], hidden: [key]);

/// Submits a depot manifest as JSON; this is not a binary or multipart upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AdminDepotUpload {
    /// The existing game.
    pub game_id: String,
    /// The version name.
    pub version_name: String,
    /// The encrypted manifest.
    pub manifest: DepotManifest,
    /// The complete relative file list.
    pub file_list: Vec<String>,
}

/// The newly registered unimported version id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdminDepotUploaded {
    /// The version id, not a task id.
    pub id: String,
}
