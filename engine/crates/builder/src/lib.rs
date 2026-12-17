// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Manifest and locator construction for impluvium.

#![forbid(unsafe_code)]

mod chunk;
mod input;
mod layers;
mod locator;
mod manifest;
mod snapshot;
mod walk;

pub use impluvium_protocol::manifest::{Profile, VersionMetadata};
pub use input::{InputEntry, InputKind, InputScan, Inventory, ReadError, ReadErrorKind};
pub use layers::{
    LayerError, LayerInput, LayerRules, LayeredBuild, MAX_LAYER_ROOTS, build_layers,
    build_layers_checked,
};
pub use locator::{
    ChunkLocation, Locator, LocatorError, MAX_LOCATOR_BYTES, ResolveError, SourceFile,
};
pub use manifest::{BuildError, build_manifest};
pub use walk::{InventoryError, MAX_REPORTED_REJECTIONS, Rejection, RejectionReason};
