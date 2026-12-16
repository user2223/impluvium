// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Launch state and release primitives for impluvium.

#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
pub mod start_gate;
