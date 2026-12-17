// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

mod cases;
mod network;
mod pki;
mod proxies;

use std::{
    net::{Ipv4Addr, TcpListener},
    pin::Pin,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

use ::http::{Method as HttpMethod, Request, Response, Version, header};
use bytes::Bytes;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport};
use http_body::{Body, Frame};
use impluvium_protocol::{
    api::{self, Codec, errors::Code},
    connect::impluvium::v2::{AuthServiceClient, DeviceServiceClient, LibraryServiceClient},
    hash::Algorithm,
    proto::impluvium::v2::{
        BeginSessionRequest, BeginSessionResponse, ErrorReason, GetGameRequest, GetGameResponse,
        ListDevicesResponse, RevokeSelfResponse,
    },
};

use crate::{
    error::{Diagnostic, Reason},
    http::{Http, ObservedHead},
    raw,
    response::{Binding, Chunk, Outcome},
    rpc::{self, Error, Settings},
    transport::{BaseUrl, DepotTargets, Method},
    trust::{Platform, Tls},
};

use cases::{Case, Expected};
use network::{DEADLINE, Framing, Protocol, Server, run};

const AGENT: &str = "impluvium-test/0.1.0 (linux; x86_64)";
const ID: &str = "33333333-3333-3333-3333-333333333333";

#[derive(Clone)]
struct Probe<T> {
    inner: T,
    entered: Arc<AtomicUsize>,
    transport_ok: Arc<AtomicUsize>,
    version: Version,
    status: u16,
    has_length: bool,
    nonempty: bool,
}

struct ProbeBody {
    inner: ClientBody,
    entered: Arc<AtomicUsize>,
    polled: bool,
}

impl Body for ProbeBody {
    type Data = Bytes;
    type Error = connectrpc::ConnectError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        if !this.polled {
            this.polled = true;
            this.entered.fetch_add(1, Ordering::SeqCst);
        }
        Pin::new(&mut this.inner).poll_frame(cx)
    }
}

impl<T: ClientTransport<ResponseBody = ClientBody, Error = Error>> ClientTransport for Probe<T> {
    type ResponseBody = ProbeBody;
    type Error = Error;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<ProbeBody>, Error>> {
        let this = self.clone();
        Box::pin(async move {
            let response = this.inner.send(request).await?;
            assert_eq!(response.version(), this.version);
            assert_eq!(response.status().as_u16(), this.status);
            let length = response.headers().get(header::CONTENT_LENGTH);
            assert!(!response.headers().contains_key(header::TRANSFER_ENCODING));
            if this.nonempty {
                assert_eq!(length.is_some(), this.has_length);
            }
            if let Some(length) = length {
                let advertised = length.to_str().unwrap().parse::<u64>().unwrap();
                assert_eq!(Some(advertised), response.body().size_hint().exact());
            }
            this.transport_ok.fetch_add(1, Ordering::SeqCst);
            Ok(response.map(|inner| ProbeBody {
                inner,
                entered: this.entered,
                polled: false,
            }))
        })
    }
}

async fn generated(
    http: &Http,
    settings: Settings,
    protocol: Protocol,
    framing: Framing,
    codec: Codec,
    case: &Case,
) {
    let entered = Arc::new(AtomicUsize::new(0));
    let transport_ok = Arc::new(AtomicUsize::new(0));
    let config = settings.client_config(codec).unwrap();
    let transport = Probe {
        inner: http.rpc(settings, codec),
        entered: entered.clone(),
        transport_ok: transport_ok.clone(),
        version: protocol.version(),
        status: case.status,
        has_length: matches!(framing, Framing::Length),
        nonempty: !case.body.is_empty(),
    };
    let result = match case.method {
        Method::RevokeSelf => AuthServiceClient::new(transport, config)
            .revoke_self(Default::default())
            .await
            .map(|r| {
                let _ = r.into_owned();
            }),
        Method::ListDevices => DeviceServiceClient::new(transport, config)
            .list_devices(Default::default())
            .await
            .map(|r| {
                let _ = r.into_owned();
            }),
        Method::GetGame => LibraryServiceClient::new(transport, config)
            .get_game(GetGameRequest {
                game_id: ID.into(),
                ..Default::default()
            })
            .await
            .map(|r| {
                let _ = r.into_owned();
            }),
        Method::BeginSession => AuthServiceClient::new(transport, config)
            .begin_session(BeginSessionRequest {
                device_id: ID.into(),
                ..Default::default()
            })
            .await
            .map(|r| {
                let _ = r.into_owned();
            }),
        _ => unreachable!(),
    };
    match case.expected {
        Expected::Success => result.unwrap(),
        Expected::Rpc {
            code,
            unknown_details,
            revoked,
        } => {
            let error = result.unwrap_err();
            assert_eq!(rpc::diagnostic(&error), None, "{}", case.name);
            assert_eq!(error.code, code, "{}", case.name);
            assert_eq!(error.details.len(), unknown_details + usize::from(revoked));
            for detail in &error.details[..unknown_details] {
                assert_eq!(detail.type_url, "future.Detail");
            }
            if revoked {
                let detail = &error.details[unknown_details];
                assert_eq!(detail.type_url, "impluvium.v2.ErrorInfo");
                // Decode the actual returned detail through the protocol reader.
                let body = serde_json::json!({
                    "code": "unauthenticated",
                    "details": [detail],
                });
                let checked = impluvium_protocol::decode::decode_error_body(
                    &serde_json::to_vec(&body).unwrap(),
                )
                .unwrap();
                assert_eq!(checked.wire().reason, Some(ErrorReason::DeviceRevoked));
            }
        }
        Expected::Rejected(reason) => {
            assert_eq!(
                rpc::diagnostic(&result.unwrap_err()).map(|d| d.reason),
                Some(reason),
                "{}",
                case.name
            );
        }
    }
    let expected = usize::from(!matches!(case.expected, Expected::Rejected(_)));
    assert_eq!(
        transport_ok.load(Ordering::SeqCst),
        expected,
        "transport: {}",
        case.name
    );
    assert_eq!(
        entered.load(Ordering::SeqCst),
        expected,
        "decoder boundary: {}",
        case.name
    );
}

fn http_client(tls: &Tls, protocol: Protocol) -> Http {
    let http = Http::new(tls, AGENT, DEADLINE).unwrap();
    match protocol {
        Protocol::H1 => http,
        Protocol::H2 => http.http2_prior_knowledge(),
    }
}

fn decode_object(method: Method, codec: Codec, bytes: &[u8]) -> Result<(), Diagnostic> {
    // Fixture objects carry RPC-shaped payloads. Their application decoder uses
    // the protocol's public typed readers, after the shipping GET reader accepts
    // their HTTP status, head and body.
    match method {
        Method::ListDevices => {
            api::decode_generic::<ListDevicesResponse>(codec, bytes, ()).map(|_| ())
        }
        Method::RevokeSelf => {
            api::decode_generic::<RevokeSelfResponse>(codec, bytes, ()).map(|_| ())
        }
        Method::GetGame => api::decode_generic::<GetGameResponse>(codec, bytes, ID).map(|_| ()),
        Method::BeginSession => {
            api::decode_generic::<BeginSessionResponse>(codec, bytes, ()).map(|_| ())
        }
        _ => unreachable!(),
    }
}

async fn download(http: &Http, settings: &Settings, codec: Codec, case: &Case) {
    let content_type = match codec {
        Codec::Binary => "application/proto",
        Codec::Json => "application/json",
    };
    let binding = Binding::object(case.method.response_limit(), content_type);
    let url = format!("{}/api/v2/objects/fixture", settings.base.serialized());
    let result = http.get(&settings.policy(true), &url, binding).await;
    match case.expected {
        Expected::Success => {
            let Outcome::Success(body) = result.unwrap() else {
                panic!("expected successful GET: {}", case.name);
            };
            decode_object(case.method, codec, body.bytes()).unwrap();
        }
        Expected::Rejected(reason) => {
            if matches!(
                reason,
                Reason::response_too_large
                    | Reason::broken_error_body
                    | Reason::request_too_large
                    | Reason::rate_limited
                    | Reason::server_unavailable
                    | Reason::redirect_not_allowed
                    | Reason::unsupported_content_encoding
            ) {
                assert!(
                    matches!(result, Err(Error::Rejected(d)) if d.reason == reason),
                    "GET transport: {}",
                    case.name
                );
            } else {
                let Outcome::Success(body) = result.unwrap() else {
                    panic!("expected a payload for the schema reader: {}", case.name);
                };
                let actual = decode_object(case.method, codec, body.bytes()).unwrap_err();
                assert_eq!(actual.reason, reason, "GET payload: {}", case.name);
            }
        }
        Expected::Rpc { code, revoked, .. } => {
            let Outcome::Error(body) = result.unwrap() else {
                panic!("expected checked error: {}", case.name);
            };
            let code = match code {
                connectrpc::ErrorCode::Unknown => Code::unknown,
                connectrpc::ErrorCode::Unauthenticated => Code::unauthenticated,
                _ => unreachable!(),
            };
            assert_eq!(body.code(), code);
            assert_eq!(body.info().is_some(), revoked);
            assert_eq!(
                body.wire().reason,
                revoked.then_some(ErrorReason::DeviceRevoked)
            );
        }
    }
}

async fn discovery(http: &Http, settings: &Settings, case: &Case) {
    let url = format!("{}/api/info", settings.base.serialized());
    let outcome = http
        .get(&settings.policy(true), &url, Binding::discovery())
        .await
        .unwrap();
    let Outcome::Success(body) = outcome else {
        panic!("expected discovery HTTP success: {}", case.name);
    };
    match case.expected {
        Expected::Success => {
            let info = body.discovery().unwrap();
            assert_eq!(info.instance_id, ID);
            assert_eq!(info.manifest_formats, [3]);
        }
        Expected::Rejected(reason) => {
            assert_eq!(
                body.discovery().unwrap_err().reason,
                reason,
                "{}",
                case.name
            );
        }
        Expected::Rpc { .. } => unreachable!(),
    }
}

fn replies(cases: &[Case]) -> Vec<Case> {
    cases
        .iter()
        .cloned()
        .chain(cases::discovery_cases())
        .collect()
}

fn check_wire_head(
    heads: &Mutex<Vec<ObservedHead>>,
    protocol: Protocol,
    framing: Framing,
    case: &Case,
) {
    let mut heads = heads.lock().unwrap();
    assert_eq!(heads.len(), 1, "wire heads for {}", case.name);
    let head = heads.pop().unwrap();
    assert_eq!(head.version, protocol.version(), "{}", case.name);
    assert_eq!(head.status.as_u16(), case.status, "{}", case.name);
    assert_eq!(head.headers[header::CONTENT_TYPE], case.content_type);
    assert_eq!(
        head.headers
            .get(header::CONTENT_ENCODING)
            .map(|v| v.to_str().unwrap()),
        case.encoding,
        "{}",
        case.name
    );
    let lengths: Vec<_> = head
        .headers
        .get_all(header::CONTENT_LENGTH)
        .iter()
        .map(|value| value.to_str().unwrap().parse::<usize>().unwrap())
        .collect();
    if case.body.is_empty() {
        // A proxy can normalize an empty body to or from Content-Length: 0.
        assert!(lengths.is_empty() || lengths == [0], "{}", case.name);
    } else if matches!(framing, Framing::Length) {
        assert_eq!(lengths, [case.body.len()], "{}", case.name);
    } else {
        assert!(
            lengths.is_empty(),
            "streaming row was reframed: {}",
            case.name
        );
    }
}

async fn matrix(
    server: &Server,
    url: &str,
    tls: &Tls,
    protocol: Protocol,
    framing: Framing,
    codec: Codec,
    cases: &[Case],
) {
    let heads = Arc::new(Mutex::new(Vec::new()));
    let mut http = http_client(tls, protocol);
    http.observed_heads = Some(heads.clone());
    let recovery = Settings::new(BaseUrl::parse(&format!("{url}/0")).unwrap());
    for (index, case) in cases.iter().enumerate() {
        let settings = Settings::new(BaseUrl::parse(&format!("{url}/{index}")).unwrap());
        generated(&http, settings.clone(), protocol, framing, codec, case).await;
        check_wire_head(&heads, protocol, framing, case);
        download(&http, &settings, codec, case).await;
        check_wire_head(&heads, protocol, framing, case);
        generated(&http, recovery.clone(), protocol, framing, codec, &cases[0]).await;
        check_wire_head(&heads, protocol, framing, &cases[0]);
        download(&http, &recovery, codec, &cases[0]).await;
        check_wire_head(&heads, protocol, framing, &cases[0]);
    }
    let discovery_cases = cases::discovery_cases();
    for (index, case) in discovery_cases.iter().enumerate() {
        let index = cases.len() + index;
        let settings = Settings::new(BaseUrl::parse(&format!("{url}/{index}")).unwrap());
        discovery(&http, &settings, case).await;
        check_wire_head(&heads, protocol, framing, case);
    }
    let records = server.records.lock().unwrap();
    assert_eq!(records.len(), cases.len() * 4 + discovery_cases.len());
    let (rpc_and_object, discovery) = records.split_at(cases.len() * 4);
    for pair in rpc_and_object.as_chunks::<2>().0 {
        assert_eq!(pair[0].method, HttpMethod::POST);
        assert_eq!(pair[1].method, HttpMethod::GET);
        assert!(pair[0].path.contains("/api/v2/"));
        assert!(pair[1].path.ends_with("/api/v2/objects/fixture"));
    }
    for record in discovery {
        assert_eq!(record.method, HttpMethod::GET);
        assert!(record.path.ends_with("/api/info"));
    }
    for record in records.iter() {
        assert_eq!(record.headers["accept-encoding"], "identity");
        assert_eq!(record.headers["user-agent"], AGENT);
        for header in ["authorization", "proxy-authorization", "cookie", "referer"] {
            assert!(!record.headers.contains_key(header));
        }
    }
}

#[test]
fn direct_contract_matrix() {
    run(async {
        let pki = pki::Pki::new(false, false, true);
        let tls = pki.tls();
        for codec in [Codec::Binary, Codec::Json] {
            let cases = cases::cases(codec);
            for protocol in [Protocol::H1, Protocol::H2] {
                for framing in Framing::ALL {
                    let acceptor = tokio_rustls::TlsAcceptor::from(pki.server_config(protocol));
                    let server = Server::start(replies(&cases), protocol, framing, Some(acceptor));
                    let url = format!("https://{}", server.addr);
                    matrix(&server, &url, &tls, protocol, framing, codec, &cases).await;
                    for record in server.records.lock().unwrap().iter() {
                        assert_eq!(record.version, protocol.version());
                    }
                }
            }
        }

        // Also drive both product callers with the cleartext loopback exception.
        let codec = Codec::Json;
        let cases = cases::cases(codec);
        let protocol = Protocol::H2;
        let framing = Framing::Streaming;
        let server = Server::new(replies(&cases), protocol, framing);
        matrix(
            &server,
            &server.url(),
            &tls,
            protocol,
            framing,
            codec,
            &cases,
        )
        .await;
    });
}

#[test]
fn reachable_environment_proxy_receives_no_request() {
    let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    proxy.set_nonblocking(true).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "contract::direct_contract_matrix", "--nocapture"]);
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        child.env(name, format!("http://{}", proxy.local_addr().unwrap()));
    }
    child.env("NO_PROXY", "").env("no_proxy", "");
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert!(matches!(proxy.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

#[test]
fn chunk_redirects_recheck_each_target_on_both_http_versions() {
    run(async {
        let tls = Tls::new(Platform::Linux, vec![]).unwrap();
        let foreign = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        foreign.set_nonblocking(true).unwrap();
        let chunk = Algorithm::Sha256.digest(b"x");
        let id = chunk.iter().fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            write!(hex, "{byte:02x}").unwrap();
            hex
        });
        let tail = format!("depot/v2/{}/{id}", "00".repeat(32));
        let other_manifest = format!("/1/depot/v2/{}/{id}", "01".repeat(32));
        let empty = cases::cases(Codec::Binary).remove(0);
        for protocol in [Protocol::H1, Protocol::H2] {
            for (name, hops, expected) in [
                ("five", 5, None),
                ("six", 6, Some(Reason::redirect_limit)),
                ("six-missing-location", 6, Some(Reason::redirect_limit)),
                ("port", 1, Some(Reason::redirect_cross_origin)),
                ("host", 1, Some(Reason::redirect_cross_origin)),
                ("scheme", 1, Some(Reason::redirect_cross_origin)),
                ("resource", 1, Some(Reason::redirect_target_not_allowed)),
                ("unlisted", 1, Some(Reason::redirect_target_not_allowed)),
                ("missing-location", 1, Some(Reason::invalid_url)),
            ] {
                let requests = if expected.is_none() { hops + 1 } else { hops };
                let mut rows = vec![empty.clone(); hops + 1];
                for (index, row) in rows.iter_mut().enumerate() {
                    row.content_type = "application/octet-stream";
                    row.body = b"x".to_vec();
                    if index < hops {
                        if matches!(name, "missing-location" | "six-missing-location")
                            && index + 1 == hops
                        {
                            row.status = 307;
                            row.location = None;
                            continue;
                        }
                        row.status = 302;
                        row.location = Some(match name {
                            "port" => format!("http://{}/0/{tail}", foreign.local_addr().unwrap()),
                            "host" => format!("http://localhost:$PORT/0/{tail}"),
                            "scheme" => format!("https://$AUTHORITY/0/{tail}"),
                            "resource" => other_manifest.clone(),
                            _ => format!("/{}/{tail}", index + 1),
                        });
                    }
                }
                let server = Server::new(rows, protocol, Framing::Fragmented);
                let origin = server.url();
                let base = BaseUrl::parse(&origin).unwrap();
                let urls: Vec<_> = (0..=hops)
                    .map(|index| format!("{origin}/{index}/{tail}"))
                    .collect();
                let changed = format!("{origin}{other_manifest}");
                let allowed = match name {
                    "unlisted" => vec![urls[0].as_str()],
                    "resource" => vec![urls[0].as_str(), changed.as_str()],
                    _ => urls.iter().map(String::as_str).collect(),
                };
                let settings = Settings {
                    depots: DepotTargets::from_allowed_urls(&allowed).unwrap(),
                    ..Settings::new(base)
                };
                let binding = Binding::chunk(Chunk {
                    size: 1,
                    id: chunk,
                    algorithm: Algorithm::Sha256,
                    range: None,
                })
                .unwrap();
                let http = http_client(&tls, protocol);
                let result = http.get(&settings.policy(true), &urls[0], binding).await;
                match expected {
                    Some(reason) => {
                        assert!(
                            matches!(result, Err(Error::Rejected(d)) if d.reason == reason),
                            "{name}"
                        );
                    }
                    None => {
                        assert!(
                            matches!(result.unwrap(), Outcome::Success(body) if body.chunk_accepts(b"x"))
                        );
                    }
                }
                server.assert_contacts(requests);
                let records = server.records.lock().unwrap();
                assert_eq!(records.len(), requests, "{name}: unexpected contact");
                assert!(
                    records
                        .iter()
                        .all(|record| record.version == protocol.version())
                );
            }
        }
        assert!(matches!(foreign.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    });
}

#[test]
#[ignore = "requires the checksum-pinned proxy binaries installed by CI"]
fn reverse_proxy_contract_matrix() {
    run(async {
        for name in ["caddy", "nginx"] {
            for codec in [Codec::Binary, Codec::Json] {
                let cases = cases::cases(codec);
                for framing in Framing::ALL {
                    for protocol in [Protocol::H1, Protocol::H2] {
                        let server = Server::new(replies(&cases), Protocol::H1, framing);
                        let proxy = proxies::Proxy::start(name, server.addr, protocol).await;
                        matrix(
                            &server, &proxy.url, &proxy.tls, protocol, framing, codec, &cases,
                        )
                        .await;
                    }
                }
            }
        }
    });
}
