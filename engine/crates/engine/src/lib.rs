// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Installation and verification engine for impluvium.

#![forbid(unsafe_code)]

pub mod config;
pub mod events;
pub mod install;
pub mod operation;
pub mod plan;
pub mod source;
pub mod state;

mod error;
pub use error::{Error, Result};
