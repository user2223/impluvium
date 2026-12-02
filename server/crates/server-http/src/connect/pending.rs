// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bindings for the generated services until their domain ports are available.

use std::sync::Arc;

use axum::http::{Extensions, HeaderMap};
use connectrpc::{
    ConnectError, Encodable, RequestContext, Response, ServiceRequest, ServiceResult,
};
use impluvium_protocol::{
    connect::{Method, Policy, Request, Server, impluvium::v2::*},
    proto::impluvium::v2::*,
};

use super::ConnectRoutes;

struct Pending;

fn unavailable() -> ConnectError {
    ConnectError::unimplemented("RPC implementation is unavailable")
}

#[connectrpc::async_trait]
impl Policy for Pending {
    async fn start_pairing(&self, _: &HeaderMap, _: &Extensions) -> Result<(), ConnectError> {
        Err(unavailable())
    }

    async fn access_token(
        &self,
        _: Method,
        _: &HeaderMap,
        _: &Extensions,
    ) -> Result<(), ConnectError> {
        Err(unavailable())
    }

    fn required_client_capabilities(&self) -> &[String] {
        &[]
    }

    async fn validate(&self, _: &RequestContext, _: Request<'_>) -> Result<(), ConnectError> {
        Err(unavailable())
    }
}

macro_rules! pending_methods {
    ($service:ident; $(($method:ident, $request:ty, $response:ty)),+ $(,)?) => {
        impl $service for Pending {
            $(
                fn $method<'a>(
                    &'a self,
                    _: RequestContext,
                    _: ServiceRequest<'_, $request>,
                ) -> impl Future<Output = ServiceResult<impl Encodable<$response> + Send + use<'a>>> + Send {
                    let error = unavailable();
                    async move { Err::<Response<$response>, _>(error) }
                }
            )+
        }
    };
}

pending_methods!(AuthService;
    (start_pairing, StartPairingRequest, StartPairingResponse),
    (poll_pairing, PollPairingRequest, PollPairingResponse),
    (begin_session, BeginSessionRequest, BeginSessionResponse),
    (complete_session, CompleteSessionRequest, CompleteSessionResponse),
    (revoke_self, RevokeSelfRequest, RevokeSelfResponse),
);
pending_methods!(DeviceService;
    (list_devices, ListDevicesRequest, ListDevicesResponse),
    (revoke_device, RevokeDeviceRequest, RevokeDeviceResponse),
);
pending_methods!(LibraryService;
    (list_library, ListLibraryRequest, ListLibraryResponse),
    (get_game, GetGameRequest, GetGameResponse),
    (list_versions, ListVersionsRequest, ListVersionsResponse),
    (get_version, GetVersionRequest, GetVersionResponse),
);
pending_methods!(DownloadService;
    (open_download, OpenDownloadRequest, OpenDownloadResponse),
    (refresh_ticket, RefreshTicketRequest, RefreshTicketResponse),
);

pub(crate) fn pending_routes() -> ConnectRoutes {
    let handlers = Arc::new(Pending);
    let router = connectrpc::Router::new()
        .add_service::<_, AuthServiceRegisterMarker>(handlers.clone())
        .add_service::<_, DeviceServiceRegisterMarker>(handlers.clone())
        .add_service::<_, LibraryServiceRegisterMarker>(handlers.clone())
        .add_service::<_, DownloadServiceRegisterMarker>(handlers);
    ConnectRoutes::new(Server::new(router, Pending))
}
