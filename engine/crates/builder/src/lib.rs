// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Manifest and locator construction for impluvium.

#![forbid(unsafe_code)]

mod input;
mod snapshot;
mod walk;

pub use impluvium_protocol::manifest::Profile;
pub use input::{InputEntry, InputKind, InputScan, Inventory, ReadError, ReadErrorKind};
pub use walk::{InventoryError, MAX_REPORTED_REJECTIONS, Rejection, RejectionReason};
