// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Synchronous local state operations. Use the operation context for file work
//! from an async caller.

pub mod baseline;
pub mod descriptor;
pub mod library;
pub mod steam_map;

mod codec;
mod records;
mod store;

#[cfg(all(test, target_os = "linux"))]
#[path = "../../tests/support/native_state.rs"]
mod native_tests;

pub use codec::{Counter, Digest, Identifier, ObjectIdentity, ObjectNumber, RelativePath};
pub use records::*;
pub use store::{LocalRecord, Store, move_no_replace_synced, read_bounded};
