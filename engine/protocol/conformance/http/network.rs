// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    collections::VecDeque,
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use http::{Request, Response, Version};
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use hyper::{body::Incoming, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio_rustls::TlsAcceptor;

use super::cases::Case;

pub const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
pub enum Protocol {
    H1,
    H2,
}

impl Protocol {
    pub fn alpn(self) -> &'static [u8] {
        match self {
            Self::H1 => b"http/1.1",
            Self::H2 => b"h2",
        }
    }

    pub fn version(self) -> Version {
        match self {
            Self::H1 => Version::HTTP_11,
            Self::H2 => Version::HTTP_2,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Framing {
    Length,
    Streaming,
    Fragmented,
}

impl Framing {
    pub const ALL: [Self; 3] = [Self::Length, Self::Streaming, Self::Fragmented];
}

struct Fragments {
    chunks: VecDeque<Bytes>,
    pause: bool,
    hold_open: bool,
}

impl Body for Fragments {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        if this.chunks.is_empty() && this.hold_open {
            return Poll::Pending;
        }
        if this.pause {
            this.pause = false;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        this.pause = true;
        Poll::Ready(this.chunks.pop_front().map(|b| Ok(Frame::data(b))))
    }
}

#[derive(Debug)]
pub struct Record {
    pub method: http::Method,
    pub path: String,
    pub headers: http::HeaderMap,
    pub version: Version,
}

pub struct Server {
    pub addr: SocketAddr,
    pub records: Arc<Mutex<Vec<Record>>>,
    listener: TcpListener,
    accepted: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    pub fn new(cases: Vec<Case>, protocol: Protocol, framing: Framing) -> Self {
        Self::start(cases, protocol, framing, None)
    }

    pub fn start(
        cases: Vec<Case>,
        protocol: Protocol,
        framing: Framing,
        tls: Option<TlsAcceptor>,
    ) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let incoming = tokio::net::TcpListener::from_std(listener.try_clone().unwrap()).unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        let records = Arc::new(Mutex::new(Vec::new()));
        let observed = records.clone();
        let cases = Arc::new(cases);
        let task = tokio::spawn(async move {
            loop {
                let (socket, _) = incoming.accept().await.unwrap();
                count.fetch_add(1, Ordering::Relaxed);
                let cases = cases.clone();
                let observed = observed.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    if let Some(tls) = tls {
                        if let Ok(socket) = tls.accept(socket).await {
                            serve(TokioIo::new(socket), protocol, framing, cases, observed).await;
                        }
                    } else {
                        serve(TokioIo::new(socket), protocol, framing, cases, observed).await;
                    }
                });
            }
        });
        Self {
            addr,
            records,
            listener,
            accepted,
            task,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn assert_contacts(&self, expected: usize) {
        // The accept task uses the same current-thread runtime. There is no
        // await between dequeuing a connection and counting it. Check the
        // kernel's queue as well for a dial that returned before that task ran.
        assert_eq!(self.accepted.load(Ordering::Relaxed), expected);
        assert!(
            matches!(self.listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "unexpected connection queued at the origin"
        );
    }
}

async fn serve<I>(
    socket: I,
    protocol: Protocol,
    framing: Framing,
    cases: Arc<Vec<Case>>,
    observed: Arc<Mutex<Vec<Record>>>,
) where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let service = service_fn(move |request: Request<Incoming>| {
        let cases = cases.clone();
        let observed = observed.clone();
        async move {
            let (parts, body) = request.into_parts();
            drop(body.collect().await.unwrap());
            let path = parts.uri.path().to_owned();
            let authority = parts
                .uri
                .authority()
                .map(|a| a.as_str())
                .or_else(|| parts.headers.get("host").and_then(|v| v.to_str().ok()))
                .unwrap()
                .to_owned();
            observed.lock().unwrap().push(Record {
                method: parts.method,
                path: path.clone(),
                headers: parts.headers,
                version: parts.version,
            });
            let index: usize = path.split('/').nth(1).unwrap().parse().unwrap();
            let case = &cases[index];
            let mut response = Response::builder()
                .status(case.status)
                .header("content-type", case.content_type);
            let fixed_length = matches!(framing, Framing::Length);
            if fixed_length {
                response = response.header("content-length", case.body.len());
            }
            if let Some(coding) = case.encoding {
                response = response.header("content-encoding", coding);
            }
            if case.status == 302 {
                let location = case
                    .location
                    .as_deref()
                    .unwrap_or("/redirect-must-not-be-followed")
                    .replace("$AUTHORITY", &authority)
                    .replace("$PORT", authority.rsplit(':').next().unwrap());
                response = response.header("location", location);
            }
            let size = if matches!(framing, Framing::Fragmented) {
                7
            } else {
                4096
            };
            let chunks = case.body.chunks(size).map(Bytes::copy_from_slice).collect();
            let fragments = Fragments {
                chunks,
                pause: false,
                hold_open: case.hold_open && !fixed_length,
            };
            Ok::<_, Infallible>(response.body(fragments).unwrap())
        }
    });
    match protocol {
        Protocol::H1 => {
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(socket, service)
                .await;
        }
        Protocol::H2 => {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(socket, service)
                .await;
        }
    }
}

pub fn run(future: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future);
}
