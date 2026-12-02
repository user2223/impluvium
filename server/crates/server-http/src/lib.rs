// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! HTTP adapters composing application policies with public web contracts.
//!
//! The framework router stays private to this crate. Routes are declared in
//! the [`registry`], which also produces the machine-readable inventory; the
//! [`router`] assembles the framework router from the same definitions.

pub mod api_v1;
pub mod auth;
pub mod auth_paths;
pub mod connect;
pub mod csrf;
pub mod emoji;
pub mod error;
pub mod extract;
mod guard;
pub mod headers;
pub mod health;
pub mod observe;
pub mod proxy;
pub mod registry;
pub mod request_id;
pub mod route_export;
pub mod router;
pub mod serve;
pub mod spa;

#[cfg(test)]
mod boundary_tests;

pub use server_api_types as api_types;
pub use server_domain as domain;
