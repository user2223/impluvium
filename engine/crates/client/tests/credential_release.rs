// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Real loopback TCP/TLS requests; no injected verification decision or evidence.

#![cfg(target_os = "linux")]

use std::{
    convert::Infallible,
    future::Future,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use bytes::Bytes;
use impluvium_client::{
    credentials::{Context, CredentialPurpose, CredentialSource, Identity, PairingContext},
    error::{Code, Reason, client_action},
    http::Http,
    release::Payload,
    response::{Binding, Chunk, Outcome},
    rpc::{Error, Settings, diagnostic, retry_after_seconds},
    transport::{BaseUrl, DepotTargets, Method, TrustState},
    trust::{Platform, Tls},
};
use impluvium_protocol::{
    api::{
        Codec,
        trust::{ClientVersion, Pin},
    },
    hash::Algorithm,
};
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};

#[path = "credential_release/http_source.rs"]
mod http_source;

const INSTANCE: &str = "33333333-3333-3333-3333-333333333333";
const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const FINGERPRINT: &str = "If4x36FUomFia/hUBG/SJxt77UtqvkWqWId+9H+XIbk=";
const DEADLINE: Duration = Duration::from_secs(5);

fn pin() -> Pin {
    Pin::from_stored(
        INSTANCE.into(),
        [
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ],
    )
    .unwrap()
}

fn discovery() -> Value {
    json!({
        "discovery": 1, "product": "impluvium", "serverName": "Loopback",
        "serverVersion": "test", "instanceId": INSTANCE,
        "sourceUrl": "https://source.invalid/repo", "manifestFormats": [3],
        "protocol": { "major": 2, "revision": 1, "minClientRevision": 1 },
        "keyFingerprints": [{ "role": "KEY_ROLE_CONTENT", "sha256": FINGERPRINT }]
    })
}

fn response(status: u16, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len(),
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn discovery_response(value: &Value) -> Vec<u8> {
    response(200, "application/json", &serde_json::to_vec(value).unwrap())
}

#[derive(Default)]
struct Source {
    reads: Vec<CredentialPurpose>,
    deletes: usize,
}
impl CredentialSource for Source {
    type Error = Infallible;
    type Credential = String;
    fn read(&mut self, _: Identity<'_>, purpose: CredentialPurpose) -> Result<String, Infallible> {
        self.reads.push(purpose);
        Ok(match purpose {
            CredentialPurpose::AccessToken => TOKEN.into(),
            CredentialPurpose::Proof => "proof-secret".into(),
            _ => panic!("unexpected credential read"),
        })
    }
    fn delete(&mut self, _: &Pin) -> Result<(), Infallible> {
        self.deletes += 1;
        Ok(())
    }
}

fn token(credential: Option<String>) -> Result<Payload, Error> {
    Ok(Payload::AccessToken {
        token: credential.unwrap(),
        body: Bytes::from_static(b"{}"),
    })
}

fn proof(credential: Option<String>) -> Result<Payload, Error> {
    // The proof signer is represented by the source's marker. The real send
    // path must defer this callback just as it defers an actual signing handle.
    let marker = credential.unwrap();
    Ok(Payload::Proof(Bytes::from(format!(
        "{{\"proof\":\"{marker}\"}}"
    ))))
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[derive(Debug)]
struct Record {
    head: String,
    wire_head: String,
    body: Vec<u8>,
}

impl Record {
    fn header_values(&self, name: &str) -> Vec<&str> {
        self.wire_head
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .filter(|(field, _)| field.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim_matches([' ', '\t']))
            .collect()
    }
}

fn read_request(stream: &mut impl Read) -> Option<Record> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(0) => {
                assert!(head.is_empty(), "incomplete request");
                return None;
            }
            Ok(_) => head.push(byte[0]),
            Err(e)
                if head.is_empty()
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    ) =>
            {
                return None;
            }
            Err(e) => panic!("request read failed: {e}"),
        }
        assert!(head.len() < 65_536);
    }
    let wire_head = String::from_utf8(head).unwrap();
    let head = wire_head.to_ascii_lowercase();
    assert!(!head.contains("transfer-encoding:"));
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |v| v.trim().parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    Some(Record {
        head,
        wire_head,
        body,
    })
}

struct Server {
    base: BaseUrl,
    tls: Tls,
    cert: rustls::pki_types::CertificateDer<'static>,
    listener: TcpListener,
    connections: Arc<Mutex<usize>>,
    thread: thread::JoinHandle<Vec<Vec<Record>>>,
}

enum Exchange {
    Http1(Vec<Vec<u8>>),
    Http2Chunk,
}

impl Server {
    /// Each script belongs to a distinct accepted TCP/TLS connection. Reading
    /// until EOF also detects any unexpected extra authenticated request.
    fn new(scripts: Vec<Vec<Vec<u8>>>) -> Self {
        Self::start(scripts.into_iter().map(Exchange::Http1).collect(), false)
    }

    fn h2_depot() -> Self {
        Self::start(vec![Exchange::Http2Chunk], true)
    }

    fn start(scripts: Vec<Exchange>, http2: bool) -> Self {
        let certified =
            rcgen::generate_simple_self_signed(vec![Ipv4Addr::LOCALHOST.to_string()]).unwrap();
        let cert = certified.cert.der().clone();
        let tls = Tls::new(Platform::Linux, vec![cert.clone()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());
        let mut config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.into())
            .unwrap();
        if http2 {
            config.alpn_protocols = vec![b"h2".to_vec()];
        }
        let config = Arc::new(config);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = BaseUrl::parse(&format!(
            "https://{}/prefix",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let worker_listener = listener.try_clone().unwrap();
        let connections = Arc::new(Mutex::new(0));
        let accepted = connections.clone();
        let thread = thread::spawn(move || {
            let workers: Vec<_> = scripts
                .into_iter()
                .map(|script| {
                    let deadline = Instant::now() + DEADLINE;
                    let socket = loop {
                        let connection = {
                            let mut count = accepted.lock().unwrap();
                            worker_listener.accept().inspect(|_| *count += 1)
                        };
                        match connection {
                            Ok((socket, _)) => break socket,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                assert!(
                                    Instant::now() < deadline,
                                    "expected connection was not opened"
                                );
                                thread::sleep(Duration::from_millis(1));
                            }
                            Err(e) => panic!("accept failed: {e}"),
                        }
                    };
                    socket.set_read_timeout(Some(DEADLINE)).unwrap();
                    socket.set_write_timeout(Some(DEADLINE)).unwrap();
                    let config = config.clone();
                    thread::spawn(move || {
                        let Exchange::Http1(script) = script else {
                            return h2_chunk_response(config, socket);
                        };
                        let mut stream =
                            StreamOwned::new(ServerConnection::new(config).unwrap(), socket);
                        let mut records = Vec::new();
                        while let Some(record) = read_request(&mut stream) {
                            let reply = script
                                .get(records.len())
                                .expect("unexpected request on physical connection");
                            records.push(record);
                            stream.write_all(reply).unwrap();
                            stream.flush().unwrap();
                            if reply
                                .windows(19)
                                .any(|w| w.eq_ignore_ascii_case(b"connection: close\r\n"))
                            {
                                break;
                            }
                        }
                        assert_eq!(records.len(), script.len());
                        records
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        Self {
            base,
            tls,
            cert,
            listener,
            connections,
            thread,
        }
    }
    fn assert_connections(&self, expected: usize) {
        // Count any dial still queued in the listener, including connections
        // the client already dropped without completing TLS or sending headers.
        let accepted = self.connections.lock().unwrap();
        let mut queued = 0;
        loop {
            match self.listener.accept() {
                Ok(_) => queued += 1,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("accept failed: {error}"),
            }
        }
        assert_eq!(*accepted + queued, expected);
    }
    fn http(&self) -> Http {
        Http::new(&self.tls, "impluvium-test/0.1.0 (linux; x86_64)", DEADLINE).unwrap()
    }
    fn finish(self) -> Vec<Vec<Record>> {
        self.thread.join().unwrap()
    }

    async fn finish_async(self) -> Vec<Vec<Record>> {
        // Keep the runtime free to close the sockets while the workers read to EOF.
        tokio::task::spawn_blocking(move || self.finish())
            .await
            .unwrap()
    }
}

fn h2_chunk_response(config: Arc<ServerConfig>, socket: std::net::TcpStream) -> Vec<Record> {
    use http_body_util::Full;
    use hyper::service::service_fn;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use std::fmt::Write as _;

    socket.set_nonblocking(true).unwrap();
    run(async move {
        let socket = tokio::net::TcpStream::from_std(socket).unwrap();
        let accept = tokio_rustls::TlsAcceptor::from(config).accept(socket);
        let tls = tokio::time::timeout(DEADLINE, accept)
            .await
            .unwrap()
            .unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let observed = records.clone();
        let service = service_fn(move |request: http::Request<hyper::body::Incoming>| {
            let observed = observed.clone();
            async move {
                assert_eq!(request.method(), http::Method::GET);
                assert_eq!(request.version(), http::Version::HTTP_2);
                let mut wire_head = format!("GET {} HTTP/2\r\n", request.uri().path());
                for (name, value) in request.headers() {
                    write!(wire_head, "{name}: {}\r\n", value.to_str().unwrap()).unwrap();
                }
                observed.lock().unwrap().push(Record {
                    head: wire_head.to_ascii_lowercase(),
                    wire_head,
                    body: Vec::new(),
                });
                Ok::<_, Infallible>(
                    http::Response::builder()
                        .header("content-type", "application/octet-stream")
                        .body(Full::new(Bytes::from_static(b"x")))
                        .unwrap(),
                )
            }
        });
        let connection = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service);
        // The client may close the connection as soon as it reads the chunk.
        let _ = tokio::time::timeout(DEADLINE * 2, connection)
            .await
            .unwrap();
        std::mem::take(&mut *records.lock().unwrap())
    })
}

fn assert_discovery(record: &Record) {
    assert!(record.head.starts_with("get /prefix/api/info "));
    assert!(!record.head.contains("authorization:"));
    assert!(!record.head.contains("cookie:"));
    assert!(record.body.is_empty());
}

#[test]
fn credential_rpc_preserves_valid_retry_hints_on_broken_429s() {
    for (content_type, body) in [
        ("text/html", vec![]),
        ("application/json", b"{".to_vec()),
        ("application/json", vec![b' '; 65_537]),
    ] {
        for (hint, delay) in [(b"7".as_slice(), Some(7)), (&[0x80], None)] {
            let mut rate_limit = format!(
                "HTTP/1.1 429 Too Many Requests\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nRetry-After: ",
                body.len()
            )
            .into_bytes();
            rate_limit.extend_from_slice(hint);
            rate_limit.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
            rate_limit.extend_from_slice(&body);
            let server = Server::new(vec![vec![discovery_response(&discovery()), rate_limit]]);
            let http = server.http();
            let mut context = Context::new(server.base.clone(), pin());
            let mut source = Source::default();
            run(async {
                let mut connection = http
                    .credential_connection(Settings::new(server.base.clone()), &mut context)
                    .unwrap();
                connection
                    .verify(ClientVersion::default(), &[])
                    .await
                    .unwrap();
                let error = connection
                    .rpc(Method::ListDevices, Codec::Json, &mut source, token)
                    .await
                    .err()
                    .unwrap();
                assert_eq!(diagnostic(&error).unwrap().reason, Reason::rate_limited);
                assert_eq!(retry_after_seconds(&error), delay);
            });
            assert_eq!(context.pin(), &pin());
            assert_eq!(context.trust_state(), TrustState::Trusted);
            assert_eq!(source.reads, [CredentialPurpose::AccessToken]);
            assert_eq!(source.deletes, 0);
            let requests = server.finish();
            let [discovery, rpc] = requests[0].as_slice() else {
                panic!("expected discovery and one RPC")
            };
            assert_discovery(discovery);
            assert!(
                rpc.head
                    .starts_with("post /prefix/api/v2/impluvium.v2.deviceservice/listdevices ")
            );
            assert!(rpc.head.contains(&format!(
                "authorization: bearer {}\r\n",
                TOKEN.to_ascii_lowercase()
            )));
        }
    }
}

#[test]
fn discovery_errors_keep_their_meaning_and_release_no_credential() {
    for (status, body, expected, delay) in [
        (
            503,
            // reason = SERVER_STARTING, retry_after_seconds = 5
            r#"{"code":"unavailable","details":[{"type":"impluvium.v2.ErrorInfo","value":"CBQYBQ"}]}"#,
            (Code::unavailable, 20),
            Some(5),
        ),
        (
            429,
            // reason = RATE_LIMITED
            r#"{"code":"resource_exhausted","details":[{"type":"impluvium.v2.ErrorInfo","value":"CBM"}]}"#,
            (Code::resource_exhausted, 19),
            None,
        ),
    ] {
        let server = Server::new(vec![vec![response(
            status,
            "application/json",
            body.as_bytes(),
        )]]);
        let http = server.http();
        let mut context = Context::new(server.base.clone(), pin());
        let mut source = Source::default();
        run(async {
            let mut connection = http
                .credential_connection(Settings::new(server.base.clone()), &mut context)
                .unwrap();
            let error = connection
                .verify(ClientVersion::default(), &[])
                .await
                .err()
                .unwrap();
            let Error::Discovery(body) = &error else {
                panic!("unexpected error: {error}")
            };
            let reason = body.info().unwrap().reason.to_i32();
            assert_eq!((body.code(), reason), expected);
            assert!(client_action(body.code(), reason).is_some());
            assert!(diagnostic(&error).is_none());
            assert_eq!(retry_after_seconds(&error), delay);
            assert!(matches!(
                connection
                    .rpc(Method::ListDevices, Codec::Json, &mut source, token)
                    .await,
                Err(Error::CredentialsRequireVerifiedConnection)
            ));
        });
        assert_eq!(context.trust_state(), TrustState::Trusted);
        assert!(source.reads.is_empty());
        assert_eq!(source.deletes, 0);
        assert_discovery(&server.finish()[0][0]);
    }
}

#[test]
fn tls_credentials_follow_discovery_on_each_physical_connection() {
    let server = Server::new(vec![
        vec![
            discovery_response(&discovery()),
            response(200, "application/json", b"{}"),
        ],
        vec![
            discovery_response(&discovery()),
            response(200, "application/proto", b""),
        ],
    ]);
    let mut context = Context::new(server.base.clone(), pin());
    let http = server.http();
    let settings = Settings::new(server.base.clone());
    let mut source = Source::default();
    run(async {
        for codec in [Codec::Json, Codec::Binary] {
            let mut connection = http
                .credential_connection(settings.clone(), &mut context)
                .unwrap();
            assert!(matches!(
                connection
                    .rpc(Method::RevokeSelf, Codec::Json, &mut source, |_| panic!(
                        "unverified callback"
                    ))
                    .await,
                Err(Error::CredentialsRequireVerifiedConnection)
            ));
            connection
                .verify(ClientVersion::default(), &[])
                .await
                .unwrap();
            let reply = connection
                .rpc(Method::RevokeSelf, codec, &mut source, |credential| {
                    let body = match codec {
                        Codec::Json => Bytes::from_static(b"{}"),
                        Codec::Binary => Bytes::new(),
                    };
                    Ok(Payload::AccessToken {
                        token: credential.unwrap(),
                        body,
                    })
                })
                .await
                .unwrap();
            assert!(matches!(reply.outcome(), Outcome::Success(_)));
        }
    });
    assert_eq!(source.reads, vec![CredentialPurpose::AccessToken; 2]);
    assert_eq!(source.deletes, 0);
    assert_eq!(context.pin(), &pin());
    for records in server.finish() {
        assert_eq!(records.len(), 2);
        assert_discovery(&records[0]);
        assert!(records[1].head.contains(&format!(
            "authorization: bearer {}\r\n",
            TOKEN.to_ascii_lowercase()
        )));
    }
}

#[test]
fn api_document_get_checks_destination_before_reading_the_token() {
    let server = Server::new(vec![vec![
        discovery_response(&discovery()),
        response(200, "text/plain", b"data"),
    ]]);
    let foreign = TcpListener::bind("127.0.0.1:0").unwrap();
    foreign.set_nonblocking(true).unwrap();
    let foreign_url = format!(
        "https://{}/prefix/api/v2/objects/{INSTANCE}",
        foreign.local_addr().unwrap()
    );
    let url = format!("{}/api/v2/objects/{INSTANCE}", server.base.serialized());
    let http = server.http();
    let mut context = Context::new(server.base.clone(), pin());
    let mut source = Source::default();
    run(async {
        let mut connection = http
            .credential_connection(Settings::new(server.base.clone()), &mut context)
            .unwrap();
        assert!(
            matches!(connection.get(&foreign_url, Binding::object(4, "text/plain"), &mut source).await,
            Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
        );
        assert!(source.reads.is_empty());
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        assert!(
            matches!(connection.get(&foreign_url, Binding::object(4, "text/plain"), &mut source).await,
            Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
        );
        assert!(source.reads.is_empty());
        let reply = connection
            .get(&url, Binding::object(4, "text/plain"), &mut source)
            .await
            .unwrap();
        let Outcome::Success(body) = reply.into_outcome() else {
            panic!("expected object");
        };
        assert_eq!(body.bytes(), b"data");
    });
    assert!(matches!(foreign.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    assert_eq!(source.reads, vec![CredentialPurpose::AccessToken]);
    let logs = server.finish();
    assert_discovery(&logs[0][0]);
    assert!(
        logs[0][1]
            .head
            .starts_with(&format!("get /prefix/api/v2/objects/{INSTANCE} "))
    );
    assert!(logs[0][1].head.contains("authorization: bearer aaa"));
}

#[test]
fn changed_peer_key_fingerprint_and_major_preserve_pin_and_credentials() {
    let mut different_key = [0x66; 32];
    different_key[0] = 0x58;
    let different_pin = Pin::from_stored(INSTANCE.into(), different_key).unwrap();
    let different_fingerprint = impluvium_client::credentials::ticket_header(
        &Algorithm::Sha256.digest(different_pin.content_public_key()),
    )
    .unwrap();
    for (field, value, expected, stopped) in [
        (
            "instanceId",
            json!("44444444-4444-4444-4444-444444444444"),
            Reason::instance_mismatch,
            true,
        ),
        // A different advertised content key and a damaged fingerprint both
        // fail comparison, without treating a fingerprint as a replacement key.
        (
            "keyFingerprints",
            json!([{ "role": "KEY_ROLE_CONTENT", "sha256": different_fingerprint.strip_prefix("Bearer ").unwrap() }]),
            Reason::content_key_changed,
            true,
        ),
        (
            "keyFingerprints",
            json!([{ "role": "KEY_ROLE_CONTENT", "sha256": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" }]),
            Reason::content_key_changed,
            true,
        ),
        (
            "protocol",
            json!({ "major": 1, "revision": 1, "minClientRevision": 1 }),
            Reason::protocol_unsupported,
            false,
        ),
    ] {
        let mut changed = discovery();
        changed[field] = value;
        let server = Server::new(vec![
            vec![discovery_response(&discovery())],
            vec![discovery_response(&changed)],
        ]);
        let http = server.http();
        let settings = Settings::new(server.base.clone());
        let mut context = Context::new(server.base.clone(), pin());
        let mut source = Source::default();
        run(async {
            let mut first = http
                .credential_connection(settings.clone(), &mut context)
                .unwrap();
            first.verify(ClientVersion::default(), &[]).await.unwrap();
            drop(first);
            let mut replacement = http
                .credential_connection(settings.clone(), &mut context)
                .unwrap();
            let error = replacement
                .verify(ClientVersion::default(), &[])
                .await
                .unwrap_err();
            assert!(matches!(error, Error::Rejected(d) if d.reason == expected));
            let error = replacement
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, |_| {
                    panic!("rejected callback")
                })
                .await;
            if stopped {
                assert!(matches!(error, Err(Error::Rejected(d)) if d.reason == expected));
            } else {
                assert!(matches!(
                    error,
                    Err(Error::CredentialsRequireVerifiedConnection)
                ));
            }
        });
        assert_eq!(context.pin(), &pin());
        assert_eq!(source.deletes, 0);
        assert!(source.reads.is_empty());
        assert_eq!(context.trust_state() != TrustState::Trusted, stopped);
        for records in server.finish() {
            assert_eq!(records.len(), 1);
            assert_discovery(&records[0]);
        }
    }
}

#[test]
fn session_and_pairing_proofs_use_only_their_verified_connection() {
    let error = response(401, "application/json", br#"{"code":"unauthenticated"}"#);
    let server = Server::new(vec![
        vec![discovery_response(&discovery()), error.clone()],
        vec![discovery_response(&discovery()), error],
    ]);
    let http = server.http();
    let settings = Settings::new(server.base.clone());
    let mut context = Context::new(server.base.clone(), pin());
    let mut pairing = PairingContext::new(server.base.clone());
    let mut source = Source::default();
    run(async {
        let mut session = http
            .credential_connection(settings.clone(), &mut context)
            .unwrap();
        assert!(matches!(
            session
                .rpc(
                    Method::CompleteSession,
                    Codec::Json,
                    &mut source,
                    |_| panic!("early signer")
                )
                .await,
            Err(Error::CredentialsRequireVerifiedConnection)
        ));
        session.verify(ClientVersion::default(), &[]).await.unwrap();
        let reply = session
            .rpc(Method::CompleteSession, Codec::Json, &mut source, proof)
            .await
            .unwrap();
        session.cleanup(&reply, &mut source).unwrap();
        drop(session);
        let mut connection = http.pairing_connection(settings, &mut pairing).unwrap();
        assert!(matches!(
            connection
                .rpc(Method::PollPairing, Codec::Json, &mut source, |_| panic!(
                    "early signer"
                ))
                .await,
            Err(Error::CredentialsRequireVerifiedConnection)
        ));
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        connection
            .rpc(Method::PollPairing, Codec::Json, &mut source, proof)
            .await
            .unwrap();
        assert!(
            matches!(connection.rpc(Method::RevokeSelf, Codec::Json, &mut source, |_| panic!("pairing token read")).await,
            Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
        );
    });
    assert_eq!(source.reads, vec![CredentialPurpose::Proof; 2]);
    assert_eq!(source.deletes, 0);
    for records in server.finish() {
        assert_discovery(&records[0]);
        assert!(!records[1].head.contains("authorization:"));
        assert_eq!(records[1].body, br#"{"proof":"proof-secret"}"#);
    }
}

#[test]
fn a_closed_connection_never_reconnects_or_replays_credentials() {
    let mut closing = discovery_response(&discovery());
    let position = closing.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    drop(closing.splice(position..position, b"\r\nConnection: close".iter().copied()));
    let server = Server::new(vec![vec![closing]]);
    let http = server.http();
    let mut context = Context::new(server.base.clone(), pin());
    let mut source = Source::default();
    run(async {
        let mut connection = http
            .credential_connection(Settings::new(server.base.clone()), &mut context)
            .unwrap();
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        assert!(
            connection
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, token)
                .await
                .is_err()
        );
        let reads = source.reads.len();
        assert!(matches!(
            connection
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, |_| panic!(
                    "replay"
                ))
                .await,
            Err(Error::CredentialsRequireVerifiedConnection)
        ));
        assert_eq!(source.reads.len(), reads);
        assert!(
            connection
                .verify(ClientVersion::default(), &[])
                .await
                .is_err()
        );
    });
    assert_eq!(source.deletes, 0);
    let logs = server.finish();
    assert_eq!(logs[0].len(), 1);
    assert_discovery(&logs[0][0]);
}

#[test]
fn depot_get_uses_only_proven_ticket_and_rejects_api_purposes() {
    for separate_origin in [false, true] {
        let refresh = br#"{"ticket":"dGlja2V0","manifestIds":["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]}"#;
        let depot_error = response(401, "application/json", br#"{"code":"unauthenticated","details":[{"type":"impluvium.v2.ErrorInfo","value":"CAU"}]}"#);
        let mut scripts = vec![vec![
            discovery_response(&discovery()),
            response(200, "application/json", refresh),
        ]];
        if !separate_origin {
            scripts.push(vec![depot_error.clone()]);
        }
        let server = Server::new(scripts);
        let depot = separate_origin.then(|| Server::new(vec![vec![depot_error]]));
        let mut roots = vec![server.cert.clone()];
        if let Some(depot) = &depot {
            roots.push(depot.cert.clone());
        }
        let tls = Tls::new(Platform::Linux, roots).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0 (linux; x86_64)", DEADLINE).unwrap();
        let settings = Settings::new(server.base.clone());
        let depot_base = depot.as_ref().map_or(&server.base, |depot| &depot.base);
        let url = format!(
            "{}/depot/v2/{}/{}",
            depot_base.serialized(),
            "00".repeat(32),
            "00".repeat(32)
        );
        let depots = DepotTargets::from_allowed_urls(&[&url]).unwrap();
        let mut context = Context::new(server.base.clone(), pin());
        let mut source = Source::default();
        run(async {
            let mut connection = http.credential_connection(settings, &mut context).unwrap();
            connection
                .verify(ClientVersion::default(), &[])
                .await
                .unwrap();
            let reply = connection
                .rpc(Method::RefreshTicket, Codec::Json, &mut source, token)
                .await
                .unwrap();
            let (_, ticket) = connection.refresh_response(&reply).unwrap();
            let ticket = ticket.unwrap();
            assert!(
                connection
                    .depot_get(
                        &depots,
                        &url,
                        Binding::rpc(Method::RevokeSelf, Codec::Json),
                        &ticket
                    )
                    .await
                    .is_err()
            );
            let binding = Binding::chunk(Chunk {
                size: 1,
                id: [0; 32],
                algorithm: Algorithm::Sha256,
                range: None,
            })
            .unwrap();
            assert!(
                matches!(connection.depot_get(&DepotTargets::default(), &url, binding.clone(), &ticket).await,
                Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
            );
            let outcome = connection
                .depot_get(&depots, &url, binding, &ticket)
                .await
                .unwrap();
            assert!(matches!(outcome, Outcome::Error(_)));
            connection.cleanup(&reply, &mut source).unwrap();
        });
        assert_eq!(source.reads, vec![CredentialPurpose::AccessToken]);
        assert_eq!(source.deletes, 0);
        let logs = server.finish();
        assert_discovery(&logs[0][0]);
        assert!(logs[0][1].head.contains("authorization: bearer aaa"));
        let external_logs = depot.map(Server::finish);
        let record = match &external_logs {
            Some(depot_logs) => &depot_logs[0][0],
            None => &logs[1][0],
        };
        assert!(record.head.contains("authorization: bearer dglja2v0\r\n"));
        assert!(!record.head.contains(&TOKEN.to_ascii_lowercase()));
    }
}

#[test]
fn depot_origin_requires_download_and_current_local_approval() {
    for http2 in [false, true] {
        depot_approval_sequence(http2);
    }
}

fn download_descriptor(manifest: [u8; 32]) -> Bytes {
    use connectrpc::{AnyMessage, CodecFormat};
    use impluvium_protocol::{
        descriptor::ReleaseDescriptor,
        envelope,
        keys::{Content, SigningKey},
        proto::impluvium::signed::v1::Envelope,
    };

    // Public synthetic signing material, used only for this test's descriptor.
    let key = SigningKey::<Content>::from_seed(&[
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c,
        0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae,
        0x7f, 0x60,
    ]);
    assert_eq!(&key.public_key(), pin().content_public_key());
    let descriptor = ReleaseDescriptor {
        game_id: INSTANCE.into(),
        version_id: INSTANCE.into(),
        revision: 1,
        manifest_id: manifest.to_vec(),
        manifest_size: 1,
        kind: 1.into(),
        ..Default::default()
    }
    .encode(CodecFormat::Proto)
    .unwrap();
    let signature = envelope::sign_payload(envelope::RELEASE, &descriptor, &key).unwrap();
    Envelope {
        payload_type: envelope::RELEASE.as_str().into(),
        payload: descriptor.to_vec(),
        signatures: vec![signature],
        ..Default::default()
    }
    .encode(CodecFormat::Proto)
    .unwrap()
}

fn depot_approval_sequence(http2: bool) {
    use connectrpc::{AnyMessage, CodecFormat};
    use impluvium_protocol::proto::impluvium::v2::{
        DepotEndpoint, OpenDownloadRequest, OpenDownloadResponse,
    };

    let descriptor = download_descriptor([7; 32]);
    let depot = if http2 {
        Server::h2_depot()
    } else {
        Server::new(vec![vec![response(200, "application/octet-stream", b"x")]])
    };
    let download = |advertise| {
        let body = OpenDownloadResponse {
            descriptor: descriptor.to_vec(),
            ticket: b"depot-only-ticket".to_vec(),
            manifest_ids: vec![vec![7; 32]],
            depot_endpoints: vec![DepotEndpoint {
                base_url: if advertise {
                    depot.base.serialized()
                } else {
                    "https://unapproved.invalid".into()
                },
                ..Default::default()
            }],
            ..Default::default()
        }
        .encode(CodecFormat::Json)
        .unwrap();
        response(200, "application/json", &body)
    };
    let server = Server::new(vec![vec![
        discovery_response(&discovery()),
        download(true),
        download(false),
        download(true),
    ]]);
    let tls = Tls::new(
        Platform::Linux,
        vec![server.cert.clone(), depot.cert.clone()],
    )
    .unwrap();
    // Cleartext prior knowledge must not affect the TLS API peer or the TLS
    // depot. The first advertises no ALPN and the latter selects h2 when set.
    let http = Http::new(&tls, "impluvium-test/0.1.0 (linux; x86_64)", DEADLINE)
        .unwrap()
        .http2_prior_knowledge();
    let mut context = Context::new(server.base.clone(), pin());
    let mut source = Source::default();
    let chunk = Algorithm::Sha256.digest(b"x");
    let chunk_hex = chunk.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        write!(hex, "{byte:02x}").unwrap();
        hex
    });
    let url = format!(
        "{}/depot/v2/{}/{chunk_hex}",
        depot.base.serialized(),
        "07".repeat(32)
    );
    let binding = Binding::chunk(Chunk {
        size: 1,
        id: chunk,
        algorithm: Algorithm::Sha256,
        range: None,
    })
    .unwrap();
    let request = OpenDownloadRequest {
        version_id: INSTANCE.into(),
        ..Default::default()
    }
    .encode(CodecFormat::Json)
    .unwrap();
    run(async {
        let mut connection = http
            .credential_connection(Settings::new(server.base.clone()), &mut context)
            .unwrap();
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        for (advertised, locally_allowed) in [(true, false), (false, true), (true, true)] {
            let reply = connection
                .rpc(
                    Method::OpenDownload,
                    Codec::Json,
                    &mut source,
                    |credential| {
                        Ok(Payload::AccessToken {
                            token: credential.unwrap(),
                            body: request.clone(),
                        })
                    },
                )
                .await
                .unwrap();
            let (download, ticket) = connection
                .download_response(&reply, INSTANCE, Some(INSTANCE))
                .unwrap();
            let ticket = ticket.unwrap();
            assert_eq!(
                download.response().depot_endpoints[0].base_url == depot.base.serialized(),
                advertised
            );
            let origins = if locally_allowed {
                vec![depot.base.origin()]
            } else {
                vec![server.base.origin()]
            };
            let targets = DepotTargets::for_chunk(&download, &origins, &[7; 32], &chunk);
            let result = connection
                .depot_get(&targets, &url, binding.clone(), &ticket)
                .await;
            if advertised && locally_allowed {
                assert!(
                    matches!(result.unwrap(), Outcome::Success(body) if body.chunk_accepts(b"x"))
                );
                depot.assert_connections(1);
                // Recompute from current configuration before the next request.
                let removed =
                    DepotTargets::for_chunk(&download, &[server.base.origin()], &[7; 32], &chunk);
                assert!(
                    matches!(connection.depot_get(&removed, &url, binding.clone(), &ticket).await,
                    Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
                );
                depot.assert_connections(1);
            } else {
                assert!(
                    matches!(result, Err(Error::Rejected(d)) if d.reason == Reason::origin_not_allowed)
                );
                depot.assert_connections(0);
            }
        }
    });
    assert_eq!(source.reads, vec![CredentialPurpose::AccessToken; 3]);
    assert_eq!(source.deletes, 0);
    assert_eq!(context.pin(), &pin());
    let logs = depot.finish();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].len(), 1);
    let record = &logs[0][0];
    let expected_protocol = if http2 { "HTTP/2" } else { "HTTP/1.1" };
    assert_eq!(
        record
            .wire_head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .last(),
        Some(expected_protocol),
    );
    // HTTP/2 carries the authority only in :authority. Front ends such as
    // nginx reject a Host field next to it as a duplicate.
    assert_eq!(record.header_values("host").len(), usize::from(!http2));
    assert_eq!(
        record.header_values("authorization"),
        ["Bearer ZGVwb3Qtb25seS10aWNrZXQ"],
    );
    assert!(!record.wire_head.contains(TOKEN));
    assert!(record.header_values("cookie").is_empty());
    assert!(record.header_values("proxy-authorization").is_empty());
    let logs = server.finish();
    assert_eq!(logs[0].len(), 4);
    assert_discovery(&logs[0][0]);
    let access_token = format!("Bearer {TOKEN}");
    for record in &logs[0][1..] {
        assert!(
            record
                .head
                .starts_with("post /prefix/api/v2/impluvium.v2.downloadservice/opendownload ")
        );
        assert_eq!(
            record.header_values("authorization"),
            [access_token.as_str()]
        );
        let body: Value = serde_json::from_slice(&record.body).unwrap();
        assert_eq!(body["versionId"], INSTANCE);
    }
}

#[test]
fn cleanup_requires_a_verified_api_reply_and_the_specified_reason() {
    let replies = ["CAQ", "CAU", "CAY"].map(|value| {
        response(
            401,
            "application/json",
            &serde_json::to_vec(&json!({"code": "unauthenticated", "details": [{
                "type": "impluvium.v2.ErrorInfo", "value": value,
            }]}))
            .unwrap(),
        )
    });
    let mut script = vec![discovery_response(&discovery())];
    script.extend(replies);
    let server = Server::new(vec![script]);
    let http = server.http();
    let mut context = Context::new(server.base.clone(), pin());
    let mut source = Source::default();
    run(async {
        let mut connection = http
            .credential_connection(Settings::new(server.base.clone()), &mut context)
            .unwrap();
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        for expected in [0, 1, 2] {
            let before = source.deletes;
            let reply = connection
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, token)
                .await
                .unwrap();
            assert_eq!(source.deletes, before);
            connection.cleanup(&reply, &mut source).unwrap();
            assert_eq!(source.deletes, expected);
        }
    });
    assert_eq!(context.pin(), &pin());
    assert_eq!(server.finish()[0].len(), 4);
}

#[test]
fn hostile_errors_preserve_credentials_and_allow_fresh_verified_requests() {
    for (status, content_type, body, reason) in [
        (413, "text/html", b"unavailable".as_slice(), Reason::request_too_large),
        (429, "text/html", b"unavailable".as_slice(), Reason::rate_limited),
        (502, "text/html", b"unavailable".as_slice(), Reason::server_unavailable),
        (
            401,
            "application/json",
            br#"{"code":"unauthenticated","details":[{"type":"impluvium.v2.ErrorInfo","value":"CAUICA=="}]}"#.as_slice(),
            Reason::broken_error_body,
        ),
    ] {
        let server = Server::new(vec![
            vec![
                discovery_response(&discovery()),
                response(status, content_type, body),
            ],
            vec![
                discovery_response(&discovery()),
                response(200, "application/json", b"{}"),
            ],
        ]);
        let http = server.http();
        let mut context = Context::new(server.base.clone(), pin());
        let mut source = Source::default();
        run(async {
            let settings = Settings::new(server.base.clone());
            {
                let mut connection = http
                    .credential_connection(settings.clone(), &mut context)
                    .unwrap();
                connection
                    .verify(ClientVersion::default(), &[])
                    .await
                    .unwrap();
                assert!(matches!(connection.rpc(Method::RevokeSelf, Codec::Json, &mut source, token).await,
                    Err(Error::Rejected(d)) if d.reason == reason));
            }
            assert_eq!(source.deletes, 0);
            assert_eq!(context.pin(), &pin());
            let mut connection = http.credential_connection(settings, &mut context).unwrap();
            connection
                .verify(ClientVersion::default(), &[])
                .await
                .unwrap();
            let reply = connection
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, token)
                .await
                .unwrap();
            assert!(matches!(reply.outcome(), Outcome::Success(_)));
        });
        assert_eq!(source.reads, vec![CredentialPurpose::AccessToken; 2]);
        assert_eq!(source.deletes, 0);
        assert_eq!(server.finish().len(), 2);
    }
}

#[test]
fn http2_goaway_never_replaces_the_verified_sender() {
    use http_body_util::{BodyExt, Full};
    use hyper::{Response, service::service_fn};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
        task::Poll,
    };

    run(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = BaseUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let server_records = records.clone();
        let server_done = done.clone();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let records = server_records.clone();
                let done = server_done.clone();
                async move {
                    assert!(!request.headers().contains_key("authorization"));
                    records
                        .lock()
                        .unwrap()
                        .push(request.uri().path().to_owned());
                    assert!(
                        request
                            .into_body()
                            .collect()
                            .await
                            .unwrap()
                            .to_bytes()
                            .is_empty()
                    );
                    done.store(true, Ordering::SeqCst);
                    Ok::<_, Infallible>(
                        Response::builder()
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from(
                                serde_json::to_vec(&discovery()).unwrap(),
                            )))
                            .unwrap(),
                    )
                }
            });
            let builder = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
            let mut connection = Box::pin(builder.serve_connection(TokioIo::new(socket), service));
            let mut stopping = false;
            std::future::poll_fn(|cx| {
                if done.load(Ordering::SeqCst) && !stopping {
                    connection.as_mut().graceful_shutdown();
                    stopping = true;
                }
                // An immediate second poll observes a service that just returned
                // discovery and initiates GOAWAY before accepting another stream.
                match connection.as_mut().poll(cx) {
                    Poll::Pending if done.load(Ordering::SeqCst) && !stopping => {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    }
                    result => result,
                }
            })
            .await
            .unwrap();
            // Keep the reachable listener alive until the failed authenticated
            // calls finish. A reconnect must be observable, even if it sends
            // no bytes or fails before another discovery exchange.
            listener
        });
        let tls = Tls::new(Platform::Linux, vec![]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0 (linux; x86_64)", DEADLINE)
            .unwrap()
            .http2_prior_knowledge();
        let mut context = Context::new(base.clone(), pin());
        let mut source = Source::default();
        let mut connection = http
            .credential_connection(Settings::new(base), &mut context)
            .unwrap();
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        let listener = tokio::time::timeout(DEADLINE, server)
            .await
            .unwrap()
            .unwrap();
        assert!(
            connection
                .rpc(Method::RevokeSelf, Codec::Json, &mut source, token)
                .await
                .is_err()
        );
        assert!(matches!(
            connection
                .rpc(
                    Method::CompleteSession,
                    Codec::Json,
                    &mut source,
                    |_| panic!("GOAWAY proof replay")
                )
                .await,
            Err(Error::CredentialsRequireVerifiedConnection)
        ));
        assert_eq!(*records.lock().unwrap(), vec!["/api/info"]);
        assert_eq!(source.deletes, 0);
        assert!(matches!(
            listener.into_std().unwrap().accept(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    });
}

#[test]
fn canceling_discovery_drops_its_sender_without_releasing_a_credential() {
    use http_body_util::{BodyExt, Full};
    use hyper::{Response, service::service_fn};
    use hyper_util::rt::TokioIo;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        task::Poll,
    };

    run(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = BaseUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let observed = Arc::new(AtomicBool::new(false));
        let server_observed = observed.clone();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let observed = server_observed.clone();
                async move {
                    assert_eq!(request.uri().path(), "/api/info");
                    assert!(!request.headers().contains_key("authorization"));
                    assert!(
                        request
                            .into_body()
                            .collect()
                            .await
                            .unwrap()
                            .to_bytes()
                            .is_empty()
                    );
                    observed.store(true, Ordering::SeqCst);
                    // Keep discovery incomplete until the client cancels it.
                    std::future::pending::<Result<Response<Full<Bytes>>, Infallible>>().await
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(socket), service)
                .await;
        });
        let tls = Tls::new(Platform::Linux, vec![]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0 (linux; x86_64)", DEADLINE).unwrap();
        let mut context = Context::new(base.clone(), pin());
        let mut source = Source::default();
        let mut connection = http
            .credential_connection(Settings::new(base), &mut context)
            .unwrap();
        let mut verification = Box::pin(connection.verify(ClientVersion::default(), &[]));
        let expires = Instant::now() + DEADLINE;
        loop {
            std::future::poll_fn(|cx| {
                assert!(verification.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            if observed.load(Ordering::SeqCst) {
                break;
            }
            assert!(
                Instant::now() < expires,
                "discovery did not reach the server"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop(verification);
        assert!(matches!(
            connection
                .rpc(
                    Method::CompleteSession,
                    Codec::Json,
                    &mut source,
                    |_| panic!("canceled signer")
                )
                .await,
            Err(Error::CredentialsRequireVerifiedConnection)
        ));
        assert!(
            connection
                .verify(ClientVersion::default(), &[])
                .await
                .is_err()
        );
        assert!(source.reads.is_empty());
        assert_eq!(source.deletes, 0);
        server.abort();
    });
}
