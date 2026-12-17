// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Shared HTTP rules, platform TLS and a response-protected Connect transport.

pub use connectrpc::client::{ClientConfig, ServiceTransport};
pub use impluvium_protocol::{connect, proto};

pub mod credentials;
pub mod error;
pub mod http;
pub mod release;
pub mod response;
pub mod source;
pub mod transport;
pub mod trust;

pub mod rpc;

#[cfg(test)]
#[path = "../../../protocol/conformance/http/raw.rs"]
mod raw;

#[cfg(all(test, target_os = "linux"))]
#[path = "../../../protocol/conformance/http/mod.rs"]
mod contract;
