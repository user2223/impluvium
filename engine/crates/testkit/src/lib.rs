// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Simulation and test support for the impluvium engine.

#![forbid(unsafe_code)]

pub mod crash;
pub mod depot;
pub mod fault_tree;
#[cfg(target_os = "linux")]
pub mod process;
pub mod sim_tree;
