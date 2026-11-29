// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! WebSocket upgrades and their directional frame contracts.

use axum::middleware;
use axum::routing::{self, MethodFilter, MethodRouter};
use serde::{Serialize, de::DeserializeOwned};
use server_api_types::export::ShapeRoot;
use server_api_types::{ErrorCode, TS};
use server_domain::policy::Policy;

use super::{Csrf, PathTemplate, RegistryError};
use crate::error::HttpError;
use crate::router::{GateState, enforce_policy};

/// Message shapes for one direction. JSON payloads are encoded in text frames.
/// A direction without application messages uses the empty value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SocketFrames {
    text: Option<ShapeRoot>,
    json: Option<ShapeRoot>,
}

impl SocketFrames {
    /// Declares messages carried as literal or structured plain text.
    pub fn text<T: TS + 'static>() -> Result<Self, RegistryError> {
        Ok(Self {
            text: Some(ShapeRoot::of::<T>().map_err(RegistryError::InvalidShape)?),
            json: None,
        })
    }

    /// Adds the shape of the decoded JSON messages.
    pub fn with_json<T: TS + Serialize + DeserializeOwned + 'static>(
        mut self,
    ) -> Result<Self, RegistryError> {
        self.json = Some(ShapeRoot::of::<T>().map_err(RegistryError::InvalidShape)?);
        Ok(self)
    }

    /// Plain-text message type, if declared.
    pub fn text_shape(&self) -> Option<&ShapeRoot> {
        self.text.as_ref()
    }

    /// Decoded JSON message type, if declared.
    pub fn json_shape(&self) -> Option<&ShapeRoot> {
        self.json.as_ref()
    }
}

/// One registered WebSocket upgrade and the protocol it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketInfo {
    /// Literal upgrade path.
    pub path: PathTemplate,
    /// Access policy at upgrade time.
    pub policy: Policy,
    /// Shapes sent by the server.
    pub server_to_client: SocketFrames,
    /// Shapes sent by the client.
    pub client_to_server: SocketFrames,
}

impl SocketInfo {
    /// Method of the upgrade handshake.
    pub const METHOD: &'static str = "GET";
    /// Switches the connection to WebSocket.
    pub const STATUS: u16 = 101;
    /// Browser upgrades need a same-origin Origin.
    pub const CSRF: Csrf = Csrf::Required;

    /// TypeScript roots in both directions.
    pub fn shape_roots(&self) -> impl Iterator<Item = &ShapeRoot> {
        [
            self.server_to_client.text_shape(),
            self.server_to_client.json_shape(),
            self.client_to_server.text_shape(),
            self.client_to_server.json_shape(),
        ]
        .into_iter()
        .flatten()
    }
}

/// A validated upgrade placeholder. It passes through the normal policy gate.
pub struct SocketRoute {
    pub(super) info: SocketInfo,
}

impl SocketRoute {
    pub(crate) fn path(&self) -> &PathTemplate {
        &self.info.path
    }

    /// Builds a placeholder upgrade with a literal path and checked message shapes.
    pub fn placeholder(
        path: &str,
        policy: Policy,
        server_to_client: SocketFrames,
        client_to_server: SocketFrames,
    ) -> Result<Self, RegistryError> {
        let path = PathTemplate::parse(path).map_err(RegistryError::InvalidPath)?;
        if !path.params().is_empty() {
            return Err(RegistryError::PathParamMismatch(path.as_str().to_owned()));
        }
        Ok(Self {
            info: SocketInfo {
                path,
                policy,
                server_to_client,
                client_to_server,
            },
        })
    }

    pub(crate) fn into_parts(self) -> (PathTemplate, MethodRouter) {
        let gate = middleware::from_fn_with_state(
            GateState::new(self.info.policy, SocketInfo::CSRF),
            enforce_policy,
        );
        let endpoint = routing::on(MethodFilter::GET, || async {
            HttpError::new(ErrorCode::NotImplemented)
        })
        .layer(gate);
        (self.info.path, endpoint)
    }
}
