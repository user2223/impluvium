// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Simulation and test support for the impluvium engine.

#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
pub mod process;
