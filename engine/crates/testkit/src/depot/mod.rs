// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Loopback HTTP/1.1 fixture for depot v2 requests.

use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use bytes::Bytes;
use http::{HeaderValue, Method, Request, Response, header};
use http_body_util::Full;
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use impluvium_protocol::{
    decode::Reason,
    ids::ManifestId,
    ticket::{self, AcceptanceSet, Time},
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};

mod wire;

pub use wire::{bearer_header, chunk_path};

pub type ChunkId = [u8; 32];
pub type Chunks = HashMap<ChunkId, Bytes>;

pub struct Config {
    pub audience: String,
    pub keys: AcceptanceSet,
    pub now: Time,
    /// Optional endpoint prefix such as `/fixtures`. An empty prefix serves the root.
    pub path_prefix: String,
    /// Each map contains the nonempty chunk bytes keyed by their manifest's chunk IDs.
    pub manifests: HashMap<ManifestId, Chunks>,
    pub faults: Vec<Rule>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Trigger {
    /// One-based request index, including requests rejected before fault selection.
    Request(usize),
    /// Any manifest and verified ticket subject requesting this chunk.
    Chunk(ChunkId),
    ManifestChunk {
        manifest: ManifestId,
        chunk: ChunkId,
        /// When set, match only this authenticated ticket subject.
        subject: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    pub trigger: Trigger,
    pub fault: Fault,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Stall,
    /// Send part of the body before stalling.
    StallAfterPrefix,
    Reset,
    Truncate,
    Overlong,
    BitFlip,
    Status(StatusFault),
    ForbiddenRedirect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusFault {
    /// Match by request index before method dispatch or authentication.
    ServerStarting,
    Unauthorized,
    Forbidden,
    NotFound,
    LibraryChanged,
    RateLimited,
    RateLimitedUnavailable,
    Internal,
    InsufficientStorage,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestRecord {
    pub method: Method,
    pub path: String,
    /// Present after successful ticket authentication, even on scope failure.
    pub ticket_subject: Option<String>,
    pub range: Vec<HeaderValue>,
}

pub struct Server {
    addr: SocketAddr,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl Server {
    /// Bind an ephemeral loopback port on the current Tokio runtime.
    pub async fn start(config: Config) -> io::Result<Self> {
        if config.faults.iter().any(|rule| {
            rule.fault == Fault::Status(StatusFault::ServerStarting)
                && !matches!(rule.trigger, Trigger::Request(_))
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "server startup faults require a request index",
            ));
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let (stall_release, _) = watch::channel(());
        let state = Arc::new(State {
            audience: config.audience,
            keys: config.keys,
            now: config.now,
            path_prefix: config.path_prefix.trim_end_matches('/').into(),
            manifests: config.manifests,
            stall_release,
            requests: Mutex::new(Requests {
                faults: config.faults,
                log: Vec::new(),
            }),
        });
        let task = tokio::spawn(accept(listener, Arc::clone(&state)));
        Ok(Self { addr, state, task })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn base_url(&self) -> String {
        format!("http://{}{}", self.addr, self.state.path_prefix)
    }

    /// Snapshot in dispatch order. Entries contain no bearer credentials.
    pub fn requests(&self) -> Vec<RequestRecord> {
        lock(&self.state.requests).log.clone()
    }

    /// Close all connections whose stall fault has already been selected.
    pub fn release_stalls(&self) {
        let _requests = lock(&self.state.requests);
        self.state.stall_release.send_replace(());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct State {
    audience: String,
    keys: AcceptanceSet,
    now: Time,
    path_prefix: String,
    manifests: HashMap<ManifestId, Chunks>,
    stall_release: watch::Sender<()>,
    requests: Mutex<Requests>,
}

struct Requests {
    faults: Vec<Rule>,
    log: Vec<RequestRecord>,
}

impl Requests {
    fn take_fault(&mut self, matches: impl FnMut(&Rule) -> bool) -> Option<Fault> {
        let next = self.faults.iter().position(matches)?;
        Some(self.faults.remove(next).fault)
    }
}

enum Reply {
    Complete(Response<Bytes>),
    Stall(Response<Bytes>, usize, watch::Receiver<()>),
    Truncate(Response<Bytes>),
    Reset,
}

impl State {
    fn respond(&self, request: &Request<Incoming>) -> Reply {
        let mut requests = lock(&self.requests);
        let mut record = RequestRecord {
            method: request.method().clone(),
            path: request.uri().path().into(),
            ticket_subject: None,
            range: request
                .headers()
                .get_all(header::RANGE)
                .iter()
                .cloned()
                .collect(),
        };
        let reply = self.route(request, &mut requests, &mut record);
        requests.log.push(record);
        reply
    }

    fn route(
        &self,
        request: &Request<Incoming>,
        requests: &mut Requests,
        record: &mut RequestRecord,
    ) -> Reply {
        let path = record
            .path
            .strip_prefix(self.path_prefix.as_str())
            .and_then(|path| path.strip_prefix("/depot/v2/"));
        let Some(path) = path else {
            return Reply::Complete(wire::not_found());
        };
        let index = requests.log.len() + 1;
        if requests
            .take_fault(|rule| {
                rule.trigger == Trigger::Request(index)
                    && rule.fault == Fault::Status(StatusFault::ServerStarting)
            })
            .is_some()
        {
            return Reply::Complete(wire::status(StatusFault::ServerStarting, index));
        }
        if record.method != Method::GET {
            return Reply::Complete(wire::method_not_allowed());
        }

        let Some(ticket) = wire::ticket_bytes(request.headers()) else {
            return Reply::Complete(wire::unauthorized(false));
        };
        let context = ticket::Context {
            now: self.now,
            audience: &self.audience,
            subject: None,
            user_id: None,
        };
        let verified = match ticket::verify_bindings(&ticket, self.keys.trusted(), &context) {
            Ok(ticket) => ticket,
            Err(error) => {
                return Reply::Complete(wire::unauthorized(error.reason == Reason::ticket_expired));
            }
        };
        record.ticket_subject = Some(verified.claims().sub.clone());

        let Some((manifest, chunk)) =
            wire::route_ids(path).filter(|_| request.uri().query().is_none())
        else {
            return Reply::Complete(wire::not_found());
        };
        if verified.check_scope(&manifest).is_err() {
            return Reply::Complete(wire::forbidden());
        }
        let Some(bytes) = self
            .manifests
            .get(&manifest)
            .and_then(|chunks| chunks.get(&chunk))
        else {
            return Reply::Complete(wire::not_found());
        };

        let fault = requests.take_fault(|rule| match &rule.trigger {
            Trigger::Request(request) => *request == index,
            Trigger::Chunk(id) => *id == chunk,
            Trigger::ManifestChunk {
                manifest: rule_manifest,
                chunk: rule_chunk,
                subject,
            } => {
                *rule_manifest == manifest
                    && *rule_chunk == chunk
                    && subject
                        .as_deref()
                        .is_none_or(|subject| subject == verified.claims().sub.as_str())
            }
        });
        if let Some(Fault::Status(status)) = fault {
            return Reply::Complete(wire::status(status, index));
        }
        let Some(mut response) = wire::chunk_response(&record.range, chunk, bytes) else {
            return Reply::Complete(wire::invalid_range(bytes.len()));
        };

        match fault {
            Some(Fault::Stall) => Reply::Stall(response, 0, self.stall_release.subscribe()),
            Some(Fault::StallAfterPrefix) => {
                let prefix = response.body().len().saturating_sub(1);
                Reply::Stall(response, prefix, self.stall_release.subscribe())
            }
            Some(Fault::Truncate) => Reply::Truncate(response),
            Some(Fault::Reset) => Reply::Reset,
            Some(Fault::Overlong) => {
                let mut bytes = response.body().to_vec();
                bytes.push(0);
                let length = bytes.len();
                *response.body_mut() = bytes.into();
                response
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, length.into());
                Reply::Complete(response)
            }
            Some(Fault::BitFlip) => {
                let mut bytes = response.body().to_vec();
                if let Some(first) = bytes.first_mut() {
                    *first ^= 1;
                }
                *response.body_mut() = bytes.into();
                Reply::Complete(response)
            }
            Some(Fault::ForbiddenRedirect) => Reply::Complete(wire::forbidden_redirect()),
            Some(Fault::Status(_)) | None => Reply::Complete(response),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn accept(listener: TcpListener, state: Arc<State>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else { break };
                let state = Arc::clone(&state);
                connections.spawn(async move {
                    if let Err(error) = serve(socket, &state).await {
                        tracing::debug!(%error, "depot fixture connection failed");
                    }
                });
            }
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn serve(mut socket: TcpStream, state: &State) -> io::Result<()> {
    let interrupted = Mutex::new(None);
    let service = service_fn(|request| {
        let reply = state.respond(&request);
        std::future::ready(match reply {
            Reply::Complete(response) => Ok(response.map(Full::new)),
            interruption => {
                *lock(&interrupted) = Some(interruption);
                Err(io::Error::other("scripted depot transport fault"))
            }
        })
    });
    // Keep ownership of the socket after Hyper dispatches the request so the
    // malformed transfers bypass its response framing.
    let _ = http1::Builder::new()
        .half_close(true)
        .serve_connection(TokioIo::new(&mut socket), service)
        .without_shutdown()
        .await;

    match interrupted
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
    {
        Some(Reply::Reset) => socket.set_zero_linger(),
        Some(Reply::Stall(response, prefix, mut release)) => {
            socket
                .write_all(wire::response_head(&response).as_bytes())
                .await?;
            if let Some(bytes) = response.body().get(..prefix) {
                socket.write_all(bytes).await?;
            }
            let _ = release.changed().await;
            Ok(())
        }
        Some(Reply::Truncate(response)) => {
            socket
                .write_all(wire::response_head(&response).as_bytes())
                .await?;
            let bytes = response.body();
            if let Some(prefix) = bytes.get(..bytes.len().saturating_sub(1)) {
                socket.write_all(prefix).await?;
            }
            socket.shutdown().await
        }
        _ => Ok(()),
    }
}
