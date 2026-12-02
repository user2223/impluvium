// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The application mount for the protocol's protected unary Connect adapter.

mod pending;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use impluvium_protocol::connect::{MethodLimit, Policy, Server};

use crate::error::PreformattedError;
use crate::router::mark;

pub(crate) const PREFIX: &str = "/api/v2";

/// A mounted POST method and its protocol wire limits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectRouteInfo {
    /// Full application path.
    pub path: String,
    /// The contract enforced by the protected transport.
    pub limit: &'static MethodLimit,
}

/// A single protected transport and the inventory of methods it dispatches.
pub struct ConnectRoutes {
    router: Router,
    inventory: Vec<ConnectRouteInfo>,
}

impl ConnectRoutes {
    /// Takes ownership of the protected server after service and interceptor registration.
    pub fn new<P: Policy>(server: Server<P>) -> Self {
        let mut inventory: Vec<_> = server
            .registered_methods()
            .iter()
            .map(|&limit| ConnectRouteInfo {
                path: format!("{PREFIX}{}", limit.path),
                limit,
            })
            .collect();
        inventory.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Self {
            router: server
                .into_axum_router()
                .layer(middleware::from_fn(complete_response)),
            inventory,
        }
    }

    pub(crate) fn inventory(&self) -> &[ConnectRouteInfo] {
        &self.inventory
    }

    pub(crate) fn into_router(self) -> Router {
        self.router
    }
}

// The protected server owns the RPC policy order and error envelope. Apply the
// host's policy marker and cache rule to its answers, including early rejections.
async fn complete_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    mark(PreformattedError(response).into_response())
}

pub(crate) use pending::pending_routes;

#[cfg(test)]
mod tests;
