// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

mod network;
mod proxy;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::Response;
use connectrpc::{
    AnyMessage, CodecFormat, ConnectError, Dispatcher, Encodable, Interceptor, Next, Payload,
    PreEncoded, RequestContext, ServiceRequest, ServiceResult,
    interceptor::{UnaryRequest, UnaryResponse},
};
use impluvium_protocol::{
    api::{self, Codec, errors::Code},
    connect::{
        Method, Policy, Request, Server, decode_request_for_test, impluvium::v2::*,
        observe_generated_dispatch,
    },
    decode::{self, InputLimit, Reason},
    keys::{Device as DeviceKey, SigningKey},
    limits::{Kind, MessageKind, Occurrence},
    proto::impluvium::v2::*,
};
use serde_json::{Value, json};
use server_domain::credential::NoCredentials;
use server_domain::ports::accounts::NoAccounts;
use tower::ServiceExt;

use super::{ConnectRoutes, PREFIX};
use crate::{
    auth::{ExternalOrigin, Scheme, SecurityContext},
    emoji::EmojiFiles,
    health::NoDependencies,
    proxy::TrustedProxies,
    registry::{self, RegistryError},
    router::{self, ApplicationRouter},
};

const DEVICE: &str = "33333333-3333-4333-8333-333333333333";
const LIMIT: usize = 65_536;
const JSON: &str = "application/json";
const PROTO: &str = "application/proto";

fn run(future: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future);
}

fn context() -> SecurityContext {
    SecurityContext::new(
        ExternalOrigin::new(Scheme::Https, "192.0.2.1", None).unwrap(),
        TrustedProxies::default(),
        Arc::new(NoCredentials),
    )
}

#[derive(Default)]
struct Probe {
    first_decode: Arc<AtomicUsize>,
    validated: AtomicUsize,
    typed_interceptor: AtomicUsize,
    generated_dispatch: Arc<AtomicUsize>,
    handlers: AtomicUsize,
}

impl Probe {
    fn counts(&self) -> [usize; 5] {
        [
            self.first_decode.load(SeqCst),
            self.validated.load(SeqCst),
            self.typed_interceptor.load(SeqCst),
            self.generated_dispatch.load(SeqCst),
            self.handlers.load(SeqCst),
        ]
    }
}

struct TestPolicy(Arc<Probe>);

#[connectrpc::async_trait]
impl Policy for TestPolicy {
    async fn start_pairing(&self, _: &HeaderMap, _: &Extensions) -> Result<(), ConnectError> {
        Ok(())
    }

    async fn access_token(
        &self,
        _: Method,
        _: &HeaderMap,
        _: &Extensions,
    ) -> Result<(), ConnectError> {
        Ok(())
    }

    fn required_client_capabilities(&self) -> &[String] {
        &[]
    }

    async fn validate(&self, _: &RequestContext, request: Request<'_>) -> Result<(), ConnectError> {
        self.0.validated.fetch_add(1, SeqCst);
        if let Request::CompleteSession(request) = request {
            let key = SigningKey::<DeviceKey>::from_seed(&[19; 32]);
            let trusted = impluvium_protocol::keys::TrustedKeySet::new(&[
                impluvium_protocol::keys::KeyInput {
                    public_key: &key.public_key(),
                    role: impluvium_protocol::proto::impluvium::signed::v1::KeyRole::Device,
                    ticket_status: None,
                },
            ])
            .unwrap();
            impluvium_protocol::proof::verify_session(
                &request.proof,
                &trusted,
                &impluvium_protocol::proof::SessionContext {
                    instance_id: DEVICE,
                    device_id: &request.device_id,
                    challenge: request.challenge.as_slice().try_into().unwrap(),
                },
            )
            .unwrap();
        }
        Ok(())
    }
}

struct TypedProbe(Arc<Probe>);

#[connectrpc::async_trait]
impl Interceptor for TypedProbe {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        self.0.typed_interceptor.fetch_add(1, SeqCst);
        match request.ctx.path() {
            Some(path) if path == Method::BeginSession.limit().path => {
                assert_eq!(
                    request.payload.message::<BeginSessionRequest>()?.device_id,
                    DEVICE
                );
            }
            Some(path) if path == Method::CompleteSession.limit().path => {
                request.payload.message::<CompleteSessionRequest>()?;
            }
            Some(path) if path == Method::RevokeSelf.limit().path => {
                request.payload.message::<RevokeSelfRequest>()?;
            }
            Some(path) if path == Method::ListDevices.limit().path => {
                request.payload.message::<ListDevicesRequest>()?;
            }
            other => panic!("unexpected typed interceptor input: {other:?}"),
        }
        next.run(request).await
    }
}

struct Handlers {
    probe: Arc<Probe>,
    response_bytes: Bytes,
}

impl AuthService for Handlers {
    fn start_pairing<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, StartPairingRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<StartPairingResponse> + Send + use<'a>>> + Send
    {
        let error = ConnectError::unimplemented("test service");
        async move { Err::<connectrpc::Response<StartPairingResponse>, _>(error) }
    }

    fn poll_pairing<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, PollPairingRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<PollPairingResponse> + Send + use<'a>>> + Send
    {
        let error = ConnectError::unimplemented("test service");
        async move { Err::<connectrpc::Response<PollPairingResponse>, _>(error) }
    }

    fn begin_session<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, BeginSessionRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<BeginSessionResponse> + Send + use<'a>>> + Send
    {
        self.probe.handlers.fetch_add(1, SeqCst);
        let mut response = BeginSessionResponse {
            challenge: vec![1; 32],
            ..Default::default()
        };
        response
            .expires_at
            .modify(|timestamp| timestamp.seconds = 1);
        async move { connectrpc::Response::ok(response) }
    }

    fn complete_session<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, CompleteSessionRequest>,
    ) -> impl Future<
        Output = ServiceResult<impl Encodable<CompleteSessionResponse> + Send + use<'a>>,
    > + Send {
        self.probe.handlers.fetch_add(1, SeqCst);
        async { connectrpc::Response::ok(CompleteSessionResponse::default()) }
    }

    fn revoke_self<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, RevokeSelfRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<RevokeSelfResponse> + Send + use<'a>>> + Send
    {
        self.probe.handlers.fetch_add(1, SeqCst);
        let response =
            PreEncoded::<RevokeSelfResponse>::from_bytes_unchecked(self.response_bytes.clone());
        async move { connectrpc::Response::ok(response) }
    }
}

impl DeviceService for Handlers {
    fn list_devices<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, ListDevicesRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<ListDevicesResponse> + Send + use<'a>>> + Send
    {
        self.probe.handlers.fetch_add(1, SeqCst);
        let response =
            PreEncoded::<ListDevicesResponse>::from_bytes_unchecked(self.response_bytes.clone());
        async move { connectrpc::Response::ok(response) }
    }

    fn revoke_device<'a>(
        &'a self,
        _: RequestContext,
        _: ServiceRequest<'_, RevokeDeviceRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<RevokeDeviceResponse> + Send + use<'a>>> + Send
    {
        let error = ConnectError::unimplemented("test service");
        async move { Err::<connectrpc::Response<RevokeDeviceResponse>, _>(error) }
    }
}

fn services(probe: &Arc<Probe>, response_bytes: Bytes) -> connectrpc::Router {
    let handlers = Arc::new(Handlers {
        probe: probe.clone(),
        response_bytes,
    });
    connectrpc::Router::new()
        .add_service::<_, AuthServiceRegisterMarker>(handlers.clone())
        .add_service::<_, DeviceServiceRegisterMarker>(handlers)
}

fn application(probe: &Arc<Probe>) -> ApplicationRouter {
    application_with_response(probe, Bytes::new())
}

fn application_with_response(probe: &Arc<Probe>, response_bytes: Bytes) -> ApplicationRouter {
    let routes = ConnectRoutes::new(
        Server::with_decode_probe(
            services(probe, response_bytes),
            TestPolicy(probe.clone()),
            probe.first_decode.clone(),
            probe.generated_dispatch.clone(),
        )
        .with_interceptor(TypedProbe(probe.clone())),
    );
    let registry = registry::application_with_connect(
        Arc::new(NoDependencies),
        Arc::new(EmojiFiles::empty()),
        Arc::new(NoAccounts),
        routes,
    );
    router::build(registry, context())
}

fn path(method: Method) -> String {
    format!("{PREFIX}{}", method.limit().path)
}

async fn send(app: Router, method: Method, codec: &str, body: impl Into<Body>) -> Reply {
    let request = axum::http::Request::post(path(method))
        .header(header::CONTENT_TYPE, codec)
        .header("connect-protocol-version", "1")
        .body(body.into())
        .unwrap();
    Reply::read(app.oneshot(request).await.unwrap()).await
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    async fn read(response: Response) -> Self {
        let (parts, body) = response.into_parts();
        Self {
            status: parts.status,
            headers: parts.headers,
            body: to_bytes(body, 4_194_304).await.unwrap(),
        }
    }

    fn error(&self, code: Code) {
        assert_eq!(self.status.as_u16(), code.http_status());
        assert_eq!(self.headers[header::CONTENT_TYPE], JSON);
        let body = decode::decode_error_body(&self.body).unwrap();
        assert_eq!(body.code(), code);
    }

    fn success(&self, codec: &str) {
        assert_eq!(self.status, StatusCode::OK);
        assert_eq!(self.headers[header::CONTENT_TYPE], codec);
        assert_eq!(self.headers[header::CACHE_CONTROL], "no-store");
    }
}

fn begin() -> Vec<u8> {
    let mut bytes = vec![0x0a, 36];
    bytes.extend_from_slice(DEVICE.as_bytes());
    bytes
}

fn varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        bytes.push((value as u8) | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn pad_binary(mut bytes: Vec<u8>, size: usize, length_bytes: usize) -> Vec<u8> {
    // Field 100, an opaque length-delimited field in the tested schemas.
    bytes.extend_from_slice(&[0xa2, 0x06]);
    let padding = size - bytes.len() - length_bytes;
    varint(&mut bytes, padding as u64);
    assert_eq!(bytes.len() + padding, size);
    bytes.resize(size, 0);
    bytes
}

struct Rejection {
    method: Method,
    codec: &'static str,
    body: Vec<u8>,
    code: Code,
}

fn rejections() -> [Rejection; 4] {
    [
        Rejection {
            method: Method::BeginSession,
            codec: JSON,
            body: format!(r#"{{"deviceId":"{DEVICE}","device_id":"{DEVICE}"}}"#).into_bytes(),
            code: Code::invalid_argument,
        },
        Rejection {
            method: Method::BeginSession,
            codec: PROTO,
            body: [begin(), begin()].concat(),
            code: Code::invalid_argument,
        },
        Rejection {
            method: Method::BeginSession,
            codec: PROTO,
            body: vec![0x08, 0x01],
            code: Code::invalid_argument,
        },
        Rejection {
            method: Method::CompleteSession,
            codec: JSON,
            body: json!({"clientCapabilities": vec!["feature"; 65]})
                .to_string()
                .into_bytes(),
            code: Code::resource_exhausted,
        },
    ]
}

#[test]
fn registry_lists_generated_methods_and_reserves_the_mount() {
    let mut registry = registry::application();
    let inventory = registry.connect_inventory();
    let groups: [(&str, &[&str], usize); 4] = [
        (
            "AuthService",
            &[
                "StartPairing",
                "PollPairing",
                "BeginSession",
                "CompleteSession",
                "RevokeSelf",
            ],
            65_536,
        ),
        ("DeviceService", &["ListDevices", "RevokeDevice"], 1_048_576),
        (
            "LibraryService",
            &["ListLibrary", "GetGame", "ListVersions", "GetVersion"],
            4_194_304,
        ),
        (
            "DownloadService",
            &["OpenDownload", "RefreshTicket"],
            2_097_152,
        ),
    ];
    let inventory_json: Value =
        serde_json::from_str(&crate::route_export::render(&registry)).unwrap();
    let entries = inventory_json["connect"].as_array().unwrap();
    assert_eq!(inventory.len(), 13);
    assert_eq!(entries.len(), inventory.len());
    for (service, methods, response_bytes) in groups {
        for method in methods {
            let path = format!("{PREFIX}/impluvium.v2.{service}/{method}");
            let index = inventory
                .iter()
                .position(|entry| entry.path == path)
                .unwrap();
            let limit = inventory[index].limit;
            assert_eq!(limit.request_bytes, LIMIT);
            assert_eq!(limit.response_bytes, response_bytes);
            assert_eq!(entries[index]["path"], path);
            assert_eq!(entries[index]["method"], "POST");
            assert_eq!(entries[index]["limits"]["max_request_body_bytes"], LIMIT);
            assert_eq!(
                entries[index]["limits"]["max_response_body_bytes"],
                response_bytes
            );
        }
    }
    assert_eq!(
        registry.register_connect(super::pending_routes()),
        Err(RegistryError::DuplicateConnect)
    );
    for path in [
        "/api/v2",
        "/api/v2/extra",
        "/api/{version}/extra",
        "/{area}/v2/extra",
    ] {
        use crate::registry::{Contract, Limits, PathTemplate, ResponseKind, Route};
        let route = Route::ungated_for_test(
            crate::registry::Method::Get,
            PathTemplate::parse(path).unwrap(),
            server_domain::policy::Policy::public("fixture").unwrap(),
            Contract::new(
                ResponseKind::Empty,
                &[204],
                Limits::new(0, std::time::Duration::from_secs(1)),
            ),
            axum::routing::get(|| async { StatusCode::NO_CONTENT }),
        );
        assert_eq!(
            registry.register(route),
            Err(RegistryError::ConnectPathConflict(path.into()))
        );
    }
}

#[test]
fn application_mount_preserves_connect_errors_and_dispatch_order() {
    run(async {
        let app = router::build(registry::application(), context()).into_router();
        let method = Method::BeginSession;
        let malformed = send(app.clone(), method, PROTO, [begin(), begin()].concat()).await;
        malformed.error(Code::invalid_argument);
        assert_eq!(malformed.headers[header::CACHE_CONTROL], "no-store");
        send(app.clone(), method, PROTO, begin())
            .await
            .error(Code::unimplemented);
        send(app.clone(), Method::RevokeSelf, PROTO, vec![0; LIMIT + 1])
            .await
            .error(Code::resource_exhausted);
        for (verb, path) in [("GET", path(method)), ("POST", format!("{PREFIX}/unknown"))] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method(verb)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            Reply::read(response).await.error(Code::unimplemented);
        }
    });
}

#[test]
fn missing_or_misplaced_guard_fails_the_decode_counter_contract() {
    run(async {
        use axum::middleware::{Next as HttpNext, from_fn};
        use axum::response::IntoResponse;

        let method = Method::BeginSession;
        let duplicate = [begin(), begin()].concat();
        let rejected_before_decode = |reply: &Reply, probe: &Probe| {
            reply.status == StatusCode::BAD_REQUEST && probe.counts() == [0; 5]
        };

        let probe = Arc::new(Probe::default());
        let app = application(&probe).into_router();
        let protected = send(app.clone(), method, PROTO, duplicate.clone()).await;
        protected.error(Code::invalid_argument);
        assert!(rejected_before_decode(&protected, &probe));
        send(app, method, PROTO, begin()).await.success(PROTO);
        assert_eq!(probe.counts(), [1; 5]);

        for (dispatch_first, expected) in [(false, [1, 0, 0, 0, 0]), (true, [0, 0, 0, 1, 1])] {
            let probe = Arc::new(Probe::default());
            let early = probe.first_decode.clone();
            let generated = Arc::new(observe_generated_dispatch(
                services(&probe, Bytes::new()),
                probe.generated_dispatch.clone(),
            ));
            let misplaced = application(&probe).into_router().layer(from_fn(
                move |request: axum::extract::Request, next: HttpNext| {
                    let early = early.clone();
                    let generated = generated.clone();
                    async move {
                        let (parts, body) = request.into_parts();
                        let bytes = to_bytes(body, LIMIT).await.unwrap();
                        let payload = Payload::new(bytes.clone(), CodecFormat::Proto);
                        let early_result = if dispatch_first {
                            generated
                                .call_unary(
                                    method.limit().path.trim_start_matches('/'),
                                    RequestContext::new(HeaderMap::new()),
                                    payload,
                                    CodecFormat::Proto,
                                )
                                .await
                                .map(|_| ())
                        } else {
                            decode_request_for_test(method, &payload, early)
                        };
                        if let Err(error) = early_result {
                            return error.into_response();
                        }
                        next.run(axum::extract::Request::from_parts(parts, Body::from(bytes)))
                            .await
                    }
                },
            ));
            let reply = send(misplaced, method, PROTO, duplicate.clone()).await;
            reply.error(Code::invalid_argument);
            assert!(!rejected_before_decode(&reply, &probe));
            assert_eq!(probe.counts(), expected);
        }

        let probe = Arc::new(Probe::default());
        let unprotected = connectrpc::ConnectRpcService::new(observe_generated_dispatch(
            services(&probe, Bytes::new()),
            probe.generated_dispatch.clone(),
        ))
        .with_interceptor(TypedProbe(probe.clone()));
        let app = Router::new().nest(PREFIX, Router::new().fallback_service(unprotected));
        let reply = send(app, method, PROTO, duplicate).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(!rejected_before_decode(&reply, &probe));
        assert_eq!(probe.counts(), [0, 0, 1, 1, 1]);
    });
}

#[test]
fn outbound_wire_limit_depends_on_the_registered_method() {
    run(async {
        let probe = Arc::new(Probe::default());
        for size in [LIMIT, LIMIT + 1, 1_048_576, 1_048_577] {
            let bytes = pad_binary(Vec::new(), size, 3);
            let app = application_with_response(&probe, Bytes::from(bytes)).into_router();
            for (method, limit) in [
                (Method::RevokeSelf, LIMIT),
                (Method::ListDevices, 1_048_576),
            ] {
                let reply = send(app.clone(), method, PROTO, Body::empty()).await;
                if size > limit {
                    reply.error(Code::internal);
                } else {
                    reply.success(PROTO);
                    assert_eq!(reply.body.len(), size);
                }
            }
        }

        let mut device = Device {
            device_id: DEVICE.into(),
            name: "\"".repeat(128),
            platform: "Linux".into(),
            arch: "x86_64".into(),
            client_version: "1.0.0".into(),
            ..Default::default()
        };
        device.created_at.modify(|time| time.seconds = 1);
        let message = ListDevicesResponse {
            devices: vec![device],
            ..Default::default()
        };
        let binary = AnyMessage::encode(&message, CodecFormat::Proto).unwrap();
        let json = AnyMessage::encode(&message, CodecFormat::Json).unwrap();
        assert!(json.len() > binary.len());
        let app = application_with_response(&probe, binary.clone()).into_router();
        for (codec, request, expected) in [
            (PROTO, Body::empty(), binary),
            (JSON, Body::from("{}"), json),
        ] {
            let reply = send(app.clone(), Method::ListDevices, codec, request).await;
            reply.success(codec);
            assert_eq!(reply.body, expected);
        }
        let app = application(&probe).into_router();
        let reply = send(app, Method::RevokeSelf, JSON, "{}").await;
        reply.success(JSON);
        assert_eq!(reply.body.as_ref(), b"{}");
        assert_eq!(probe.counts(), [11; 5]);
    });
}

#[test]
fn required_scope_rejects_default_and_unknown_values_before_typed_decode() {
    run(async {
        let probe = Arc::new(Probe::default());
        let app = application(&probe).into_router();
        let key = SigningKey::<DeviceKey>::from_seed(&[19; 32]);
        let proof = impluvium_protocol::proof::issue_session(
            &impluvium_protocol::proof::SessionContext {
                instance_id: DEVICE,
                device_id: DEVICE,
                challenge: &[1; 32],
            },
            &key,
        )
        .unwrap();
        let request = CompleteSessionRequest {
            device_id: DEVICE.into(),
            challenge: vec![1; 32],
            proof,
            scope: SessionScope::Api.into(),
            ..Default::default()
        };
        let method = Method::CompleteSession;
        let mut value = serde_json::to_value(&request).unwrap();
        for scope in [
            json!(0),
            json!("SESSION_SCOPE_UNSPECIFIED"),
            json!(99),
            json!("FUTURE_SCOPE"),
            Value::Null,
        ] {
            value["scope"] = scope;
            send(
                app.clone(),
                method,
                JSON,
                serde_json::to_vec(&value).unwrap(),
            )
            .await
            .error(Code::invalid_argument);
        }
        for scope in [0_i64, 99, -1] {
            let mut bytes = begin();
            bytes.extend_from_slice(&[0x12, 32]);
            bytes.extend_from_slice(&request.challenge);
            bytes.push(0x1a);
            varint(&mut bytes, request.proof.len() as u64);
            bytes.extend_from_slice(&request.proof);
            bytes.push(0x28);
            varint(&mut bytes, scope as u64);
            send(app.clone(), method, PROTO, bytes)
                .await
                .error(Code::invalid_argument);
        }
        assert_eq!(probe.counts(), [0; 5]);

        send(app, method, JSON, serde_json::to_vec(&request).unwrap())
            .await
            .success(JSON);
        assert_eq!(probe.counts(), [1; 5]);
    });
}

#[test]
fn display_enum_containers_and_event_oneof_use_the_shared_profile() {
    let limit = InputLimit::body(LIMIT);
    let bytes =
        format!(r#"{{"gameId":"{DEVICE}","name":"Game","platforms":[1,0,99,"FUTURE_PLATFORM"]}}"#);
    let game = api::decode_generic::<GameSummary>(Codec::Json, bytes.as_bytes(), ()).unwrap();
    // The known platform and explicit zero survive the parser; unknown
    // display entries are discarded. Display semantics ignore explicit zero.
    assert_eq!(
        game.platforms
            .iter()
            .map(|platform| platform.to_i32())
            .collect::<Vec<_>>(),
        [1, 0],
    );
    for method in impluvium_protocol::connect::METHOD_LIMITS {
        for field in method.request.fields() {
            if matches!(field.kind, Kind::Enum(_)) {
                assert_eq!(field.occurrence, Occurrence::Scalar, "{}", field.diagnostic);
            }
        }
    }
    for bytes in [
        br#"{"heartbeat":{},"connected":null}"#.as_slice(),
        br#"{"heartbeat":{},"heartbeat":{}}"#.as_slice(),
    ] {
        assert!(matches!(
            decode::scan_json(MessageKind::ServerEvent, bytes, limit)
                .unwrap_err()
                .reason,
            Reason::oneof_conflict | Reason::duplicate_json_key
        ));
    }
    assert_eq!(
        decode::scan_binary(MessageKind::ServerEvent, &[0x5a, 0, 0x5a, 0], limit)
            .unwrap_err()
            .reason,
        Reason::oneof_conflict,
    );
    let missing_selection = impluvium_protocol::events::Receiver::default()
        .receive(b"event: connected\ndata: {\"connected\":null}\n\n")
        .unwrap_err();
    assert_eq!(missing_selection.reason, Reason::missing_field);
    assert_eq!(missing_selection.field, "ServerEvent.connected");
    assert_eq!(
        decode::scan_json(
            MessageKind::ServerEvent,
            br#"{"resyncRequired":"RESYNC_REASON_UNSPECIFIED"}"#,
            limit,
        )
        .unwrap_err()
        .reason,
        Reason::json_type_mismatch,
    );
    let (_, selected) = impluvium_protocol::events::Receiver {
        epoch: Some([0; 16]),
        ..Default::default()
    }
    .receive(concat!(
        "event: resync_required\ndata: ",
        r#"{"epoch":"AAAAAAAAAAAAAAAAAAAAAA==","time":"1970-01-01T00:00:00Z","resyncRequired":{"reason":"RESYNC_REASON_UNSPECIFIED"}}"#,
        "\n\n"
    ).as_bytes())
    .unwrap();
    assert!(matches!(
        selected.event.payload,
        Some(server_event::Payload::ResyncRequired(resync)) if resync.reason.to_i32() == 0
    ));
}
