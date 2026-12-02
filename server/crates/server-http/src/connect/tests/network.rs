// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::http::{Request, Version};
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport, full_body};
use http_body::Frame;
use hyper_util::rt::{TokioExecutor, TokioIo};
use impluvium_client::{
    response::{self, Binding, HeadDecision, Header},
    rpc::{self, ProtectedTransport, Settings},
    transport::{BaseUrl, Method as ClientMethod},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    task::JoinHandle,
};

use super::*;
use crate::serve::{BoundListener, serve};

const DEADLINE: Duration = Duration::from_secs(10);

pub(super) struct Running {
    pub(super) address: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Running {
    pub(super) async fn start(app: ApplicationRouter) -> Self {
        let listener = BoundListener::bind((Ipv4Addr::LOCALHOST, 0).into())
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, done) = oneshot::channel();
        let task = tokio::spawn(async move {
            serve(listener, app, async {
                let _ = done.await;
            })
            .await
            .unwrap();
        });
        Self {
            address,
            shutdown: Some(shutdown),
            task,
        }
    }

    pub(super) async fn stop(mut self) {
        self.shutdown.take().unwrap().send(()).unwrap();
        tokio::time::timeout(DEADLINE, &mut self.task)
            .await
            .expect("upstream did not shut down gracefully")
            .unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Framing {
    ContentLength,
    Stream,
}

struct Frames(Bytes);

impl http_body::Body for Frames {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let remaining = self.0.len();
        Poll::Ready((remaining != 0).then(|| Ok(Frame::data(self.0.split_to(remaining.min(4096))))))
    }
}

async fn call(
    address: SocketAddr,
    version: Version,
    framing: Framing,
    method: Method,
    codec: &str,
    body: Vec<u8>,
) -> Reply {
    tokio::time::timeout(DEADLINE, async {
        let socket = TokioIo::new(TcpStream::connect(address).await.unwrap());
        let request = Request::post(match version {
            Version::HTTP_2 => format!("http://{address}{}", path(method)),
            _ => path(method),
        })
        .version(version)
        .header(header::HOST, address.to_string())
        .header(header::CONTENT_TYPE, codec)
        .header("connect-protocol-version", "1");
        let request = match framing {
            Framing::ContentLength => request
                .header(header::CONTENT_LENGTH, body.len().to_string())
                .body(Body::from(body)),
            Framing::Stream => request.body(Body::new(Frames(Bytes::from(body)))),
        }
        .unwrap();
        let response = if version == Version::HTTP_2 {
            let (mut sender, connection) =
                hyper::client::conn::http2::handshake(TokioExecutor::new(), socket)
                    .await
                    .unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            sender.send_request(request).await
        } else {
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(socket).await.unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            sender.send_request(request).await
        }
        .unwrap_or_else(|error| panic!("{version:?} {framing:?} {method:?}: {error}"));
        assert_eq!(response.version(), version);
        Reply::read(response.map(Body::new)).await
    })
    .await
    .expect("HTTP request timed out")
}

fn begin_json() -> Vec<u8> {
    format!(r#"{{"deviceId":"{DEVICE}"}}"#).into_bytes()
}

fn sized_body(codec: &str, size: usize) -> Vec<u8> {
    if codec == JSON {
        let mut bytes = begin_json();
        bytes.resize(size, b' ');
        return bytes;
    }
    pad_binary(begin(), size, 3)
}

async fn recovery(address: SocketAddr, version: Version, probe: &Probe) {
    let before = probe.counts();
    call(
        address,
        version,
        Framing::ContentLength,
        Method::BeginSession,
        JSON,
        begin_json(),
    )
    .await
    .success(JSON);
    assert_eq!(probe.counts(), before.map(|count| count + 1));
}

pub(super) async fn matrix(address: SocketAddr, probe: &Probe, proxy: bool) {
    for version in [Version::HTTP_11, Version::HTTP_2] {
        for framing in [Framing::ContentLength, Framing::Stream] {
            for (codec, small) in [(JSON, begin_json()), (PROTO, begin())] {
                for body in [
                    small,
                    sized_body(codec, LIMIT - 1),
                    sized_body(codec, LIMIT),
                ] {
                    let before = probe.counts();
                    call(address, version, framing, Method::BeginSession, codec, body)
                        .await
                        .success(codec);
                    assert_eq!(probe.counts(), before.map(|count| count + 1));
                }
                let before = probe.counts();
                let reply = call(
                    address,
                    version,
                    framing,
                    Method::BeginSession,
                    codec,
                    sized_body(codec, LIMIT + 1),
                )
                .await;
                if proxy {
                    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
                    assert_eq!(infrastructure_reason(&reply), Reason::request_too_large);
                } else {
                    reply.error(Code::resource_exhausted);
                }
                assert_eq!(probe.counts(), before);
                recovery(address, version, probe).await;
            }
            for Rejection {
                method,
                codec,
                body,
                code,
            } in rejections()
            {
                let before = probe.counts();
                call(address, version, framing, method, codec, body)
                    .await
                    .error(code);
                assert_eq!(probe.counts(), before);
                recovery(address, version, probe).await;
            }
        }
        if proxy {
            let before = probe.counts();
            call(
                address,
                version,
                Framing::ContentLength,
                Method::ListDevices,
                JSON,
                b"{}".to_vec(),
            )
            .await
            .success(JSON);
            let after_device = before.map(|count| count + 1);
            assert_eq!(probe.counts(), after_device);
            // These services are absent from this fixture. Their Connect
            // error still proves each proxy routed to the application.
            for method in [Method::ListLibrary, Method::OpenDownload] {
                call(
                    address,
                    version,
                    Framing::ContentLength,
                    method,
                    JSON,
                    b"{}".to_vec(),
                )
                .await
                .error(Code::unimplemented);
                assert_eq!(probe.counts(), after_device);
            }
        }
    }
}

pub(super) fn infrastructure_reason(reply: &Reply) -> Reason {
    let headers: Vec<_> = reply
        .headers
        .iter()
        .map(|(name, value)| Header {
            name: name.as_str(),
            value: value.to_str().unwrap(),
        })
        .collect();
    let binding = Binding::rpc(ClientMethod::BeginSession, Codec::Json);
    let size = response::h2_header_list_size(
        headers
            .iter()
            .map(|h| (h.name.as_bytes(), h.value.as_bytes())),
    );
    let result = match response::head(&binding, size, reply.status.as_u16(), &headers) {
        Ok(HeadDecision::Body(mut reader)) => {
            reader.push(&reply.body).unwrap();
            reader.finish()
        }
        Err(error) => return error.reason,
        _ => panic!("expected an infrastructure RPC error"),
    };
    match result {
        Err(error) => error.reason,
        Ok(_) => panic!("infrastructure error entered the RPC outcome"),
    }
}

#[test]
fn direct_wire_matrix() {
    run(async {
        let probe = Arc::new(Probe::default());
        let running = Running::start(application(&probe)).await;
        matrix(running.address, &probe, false).await;
    });
}

#[test]
fn streaming_body_is_rejected_before_the_terminating_chunk() {
    run(async {
        let probe = Arc::new(Probe::default());
        let running = Running::start(application(&probe)).await;
        let raw = tokio::time::timeout(Duration::from_secs(3), async {
            let mut stream = TcpStream::connect(running.address).await.unwrap();
            let head = format!(
                "POST {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: {JSON}\r\nConnect-Protocol-Version: 1\r\nTransfer-Encoding: chunked\r\n\r\n10000\r\n",
                path(Method::BeginSession),
                running.address,
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&sized_body(JSON, LIMIT)).await.unwrap();
            stream.write_all(b"\r\n1\r\n \r\n").await.unwrap();
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.unwrap();
            raw
        })
        .await
        .expect("server waited for the terminating chunk");
        assert!(raw.starts_with(b"HTTP/1.1 429 "));
        assert_eq!(probe.counts(), [0; 5]);
        recovery(running.address, Version::HTTP_11, &probe).await;
    });
}

#[derive(Clone)]
struct InProcess(Router);

impl ClientTransport for InProcess {
    type ResponseBody = ClientBody;
    type Error = std::convert::Infallible;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<axum::http::Response<ClientBody>, Self::Error>> {
        let app = self.0.clone();
        Box::pin(async move {
            let response = app.oneshot(request.map(Body::new)).await?;
            let (parts, body) = response.into_parts();
            let bytes = to_bytes(body, 65_537).await.unwrap();
            Ok(axum::http::Response::from_parts(parts, full_body(bytes)))
        })
    }
}

#[test]
fn non_connect_errors_use_client_status_fallback() {
    run(async {
        use axum::middleware::{Next, from_fn};
        use axum::response::IntoResponse;

        let probe = Arc::new(Probe::default());
        for (status, reason) in [
            (StatusCode::PAYLOAD_TOO_LARGE, Reason::request_too_large),
            (StatusCode::TOO_MANY_REQUESTS, Reason::rate_limited),
            (StatusCode::BAD_GATEWAY, Reason::server_unavailable),
        ] {
            for (codec, body) in [
                ("text/html", ""),
                ("text/html", "<h1>Proxy</h1>"),
                (JSON, "{"),
            ] {
                // Model a hosting layer that answers before the guarded mount.
                let app = application(&probe).into_router().layer(from_fn(
                    move |_: axum::extract::Request, _: Next| async move {
                        let mut reply =
                            (status, [(header::CONTENT_TYPE, codec)], body).into_response();
                        if status == StatusCode::TOO_MANY_REQUESTS {
                            reply
                                .headers_mut()
                                .insert(header::RETRY_AFTER, "7".parse().unwrap());
                        }
                        reply
                    },
                ));
                let reply = send(app.clone(), Method::BeginSession, PROTO, begin()).await;
                assert_eq!(reply.status, status);
                assert_eq!(infrastructure_reason(&reply), reason);
                for codec in [Codec::Binary, Codec::Json] {
                    let base = BaseUrl::parse(&format!("http://{}", Ipv4Addr::LOCALHOST)).unwrap();
                    let transport = ProtectedTransport::new(
                        InProcess(app.clone()),
                        Settings::new(base),
                        codec,
                        true,
                    );
                    let config = transport.client_config().unwrap();
                    let client = AuthServiceClient::new(transport, config);
                    let error = client
                        .begin_session(BeginSessionRequest {
                            device_id: DEVICE.into(),
                            ..Default::default()
                        })
                        .await
                        .unwrap_err();
                    assert_eq!(rpc::diagnostic(&error).unwrap().reason, reason);
                    assert_eq!(
                        rpc::retry_after_seconds(&error),
                        (status == StatusCode::TOO_MANY_REQUESTS).then_some(7),
                    );
                }
                assert_eq!(probe.counts(), [0; 5]);
            }
        }
    });
}

pub(super) async fn unavailable(address: SocketAddr) {
    for version in [Version::HTTP_11, Version::HTTP_2] {
        let reply = call(
            address,
            version,
            Framing::ContentLength,
            Method::BeginSession,
            JSON,
            begin_json(),
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_GATEWAY);
        assert_eq!(infrastructure_reason(&reply), Reason::server_unavailable);
    }
}
