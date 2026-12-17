// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! First-install publication and recovery.

#[cfg(any(target_os = "linux", test))]
mod bootstrap;

#[cfg(target_os = "linux")]
pub use bootstrap::{BootstrapRequest, Bootstrapped, bootstrap};
