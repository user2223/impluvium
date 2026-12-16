// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Operating system interfaces for the impluvium engine.

#![allow(clippy::disallowed_methods)]

pub mod error;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "The launch connection is deferred")]
mod run_guard;
pub mod tree;
