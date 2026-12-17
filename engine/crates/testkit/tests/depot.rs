// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{io, time::Duration};

use bytes::Bytes;
use http::{HeaderName, Method, Request, Response, StatusCode, header, request};
use http_body_util::{BodyExt as _, Empty};
use hyper::{body::Incoming, client::conn::http1};
use hyper_util::rt::TokioIo;
use impluvium_protocol::{
    api::errors::{Code, ErrorBody},
    decode,
    hash::Algorithm,
    ids::ManifestId,
    keys::{DepotTicket, KeyInput, SigningKey, TicketStatus},
    proto::impluvium::{signed::v1::KeyRole, v2::ErrorReason},
    ticket::{self, AcceptanceSet, Issue, Time},
};
use impluvium_testkit::depot::{
    ChunkId, Config, Fault, Rule, Server, StatusFault, Trigger, bearer_header, chunk_path,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

const AUDIENCE: &str = "00000000-0000-4000-8000-000000000001";
const SUBJECT: &str = "00000000-0000-4000-8000-000000000002";
const USER: &str = "00000000-0000-4000-8000-000000000003";
const OTHER_SUBJECT: &str = "00000000-0000-4000-8000-000000000004";
const NOW: Time = Time {
    seconds: 1000,
    nanos: 0,
};
const DEADLINE: Duration = Duration::from_secs(5);
const PREFIX: &str = "/fixture";
const FIRST: ManifestId = [1; 32];
const SECOND: ManifestId = [2; 32];
const CONTENT: &[u8] = b"first chunk";
const OTHER: &[u8] = b"other manifest only";
const SHARED: &[u8] = b"shared chunk";
const MANIFESTS: [(ManifestId, [&[u8]; 2]); 2] =
    [(FIRST, [CONTENT, SHARED]), (SECOND, [OTHER, SHARED])];

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    server: Server,
    authorization: String,
}

impl Fixture {
    async fn start(faults: Vec<Rule>) -> TestResult<Self> {
        let key = SigningKey::from_seed(&[1; 32]);
        let keys = accepted(&key)?;
        let authorization = issue(&keys, &key, &[FIRST, SECOND], NOW, SUBJECT)?;
        let manifests = MANIFESTS
            .into_iter()
            .map(|(id, chunks)| {
                let chunks = chunks
                    .into_iter()
                    .map(|bytes| (digest(bytes), Bytes::from_static(bytes)))
                    .collect();
                (id, chunks)
            })
            .collect();
        let server = Server::start(Config {
            audience: AUDIENCE.into(),
            keys,
            now: NOW,
            path_prefix: PREFIX.into(),
            manifests,
            faults,
        })
        .await?;
        Ok(Self {
            server,
            authorization,
        })
    }

    fn request(&self, path: &str) -> request::Builder {
        Request::builder()
            .uri(path)
            .header(header::HOST, self.server.addr().to_string())
            .header(header::CONNECTION, "close")
    }

    async fn send(&self, request: request::Builder) -> TestResult<Response<Incoming>> {
        let request = request.body(Empty::<Bytes>::new())?;
        timeout(DEADLINE, async {
            let socket = TcpStream::connect(self.server.addr()).await?;
            let (mut client, connection) = http1::handshake(TokioIo::new(socket)).await?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            client.send_request(request).await.map_err(Into::into)
        })
        .await?
    }

    fn get(&self, manifest: ManifestId, bytes: &[u8]) -> request::Builder {
        self.request(&path(manifest, bytes))
            .header(header::AUTHORIZATION, self.authorization.as_str())
    }

    async fn get_first(&self) -> TestResult<Response<Incoming>> {
        self.send(self.get(FIRST, CONTENT)).await
    }

    async fn raw_get_first(&self) -> io::Result<TcpStream> {
        let mut socket = TcpStream::connect(self.server.addr()).await?;
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nAuthorization: {}\r\n\r\n",
            path(FIRST, CONTENT),
            self.server.addr(),
            self.authorization,
        );
        socket.write_all(request.as_bytes()).await?;
        Ok(socket)
    }

    async fn assert_recovered(&self) -> TestResult {
        assert_chunk(self.get_first().await?, CONTENT, digest(CONTENT), None).await
    }
}

fn accepted(key: &SigningKey<DepotTicket>) -> TestResult<AcceptanceSet> {
    AcceptanceSet::new(
        1,
        &[KeyInput {
            public_key: &key.public_key(),
            role: KeyRole::DepotTicket,
            ticket_status: Some(TicketStatus::Current),
        }],
    )
    .map_err(|error| io::Error::other(format!("{error:?}")).into())
}

fn issue(
    keys: &AcceptanceSet,
    key: &SigningKey<DepotTicket>,
    manifests: &[ManifestId],
    issued: Time,
    subject: &str,
) -> TestResult<String> {
    let ticket = ticket::issue(
        Issue {
            audience: AUDIENCE,
            subject,
            user_id: USER,
            manifest_ids: manifests,
            now: issued,
            lifetime_seconds: ticket::MIN_ISSUED_TTL_SECONDS,
        },
        keys,
        key,
    )
    .map_err(|error| io::Error::other(format!("{error:?}")))?;
    Ok(bearer_header(&ticket))
}

fn digest(bytes: &[u8]) -> ChunkId {
    Algorithm::Sha256.digest(bytes)
}

fn path(manifest: ManifestId, bytes: &[u8]) -> String {
    format!("{PREFIX}{}", chunk_path(manifest, digest(bytes)))
}

fn on_request(index: usize, fault: Fault) -> Rule {
    Rule {
        trigger: Trigger::Request(index),
        fault,
    }
}

fn header_text(response: &Response<Incoming>, name: HeaderName) -> Option<&str> {
    response.headers().get(name)?.to_str().ok()
}

async fn body(response: Response<Incoming>) -> TestResult<Bytes> {
    Ok(timeout(DEADLINE, response.into_body().collect())
        .await??
        .to_bytes())
}

async fn assert_chunk(
    response: Response<Incoming>,
    bytes: &[u8],
    chunk: ChunkId,
    content_range: Option<&str>,
) -> TestResult {
    assert_eq!(
        response.status(),
        if content_range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        },
    );
    assert_eq!(
        header_text(&response, header::CONTENT_TYPE),
        Some("application/octet-stream")
    );
    assert_eq!(
        header_text(&response, header::CONTENT_LENGTH),
        Some(bytes.len().to_string().as_str())
    );
    assert_eq!(header_text(&response, header::ACCEPT_RANGES), Some("bytes"));
    assert_eq!(
        header_text(&response, header::CACHE_CONTROL),
        Some("private, immutable")
    );
    assert_eq!(header_text(&response, header::CONTENT_RANGE), content_range);
    assert_eq!(header_text(&response, header::CONTENT_ENCODING), None);
    let path = chunk_path(FIRST, chunk);
    let (_, chunk_hex) = path
        .rsplit_once('/')
        .ok_or_else(|| io::Error::other("missing chunk ID"))?;
    assert_eq!(
        header_text(&response, header::ETAG),
        Some(format!("\"{chunk_hex}\"").as_str())
    );
    assert_eq!(body(response).await?.as_ref(), bytes);
    Ok(())
}

async fn assert_error(
    response: Response<Incoming>,
    status: StatusCode,
    code: Code,
    reason: Option<ErrorReason>,
) -> TestResult<ErrorBody> {
    assert_eq!(response.status(), status);
    assert_eq!(
        header_text(&response, header::CONTENT_TYPE),
        Some("application/json")
    );
    if status == StatusCode::UNAUTHORIZED {
        assert_eq!(
            header_text(&response, header::WWW_AUTHENTICATE),
            Some("Bearer error=\"invalid_token\""),
        );
    }
    let checked = decode::decode_error_body(&body(response).await?)
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    assert_eq!(checked.wire().code, code);
    assert_eq!(checked.wire().reason, reason);
    Ok(checked)
}

#[tokio::test]
async fn serves_every_chunk_of_both_manifests() -> TestResult {
    let fixture = Fixture::start(vec![]).await?;
    assert!(fixture.server.addr().ip().is_loopback());
    assert_ne!(fixture.server.addr().port(), 0);
    assert_eq!(
        fixture.server.base_url(),
        format!("http://{}{PREFIX}", fixture.server.addr())
    );
    for (manifest, chunks) in MANIFESTS {
        for bytes in chunks {
            let response = fixture.send(fixture.get(manifest, bytes)).await?;
            assert_chunk(response, bytes, digest(bytes), None).await?;
        }
    }
    let paths = MANIFESTS
        .into_iter()
        .flat_map(|(id, chunks)| chunks.map(|bytes| path(id, bytes)));
    let records = fixture.server.requests();
    assert_eq!(records.len(), 4);
    for (record, path) in records.iter().zip(paths) {
        assert_eq!(record.method, Method::GET);
        assert_eq!(record.path, path);
        assert_eq!(record.ticket_subject.as_deref(), Some(SUBJECT));
        assert!(record.range.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn serves_single_ranges_and_records_the_header() -> TestResult {
    let fixture = Fixture::start(vec![]).await?;
    let ranges = [
        ("bytes=0-4", b"first".as_slice(), "bytes 0-4/11"),
        ("bytes=6-", b"chunk".as_slice(), "bytes 6-10/11"),
        ("bytes=-5", b"chunk".as_slice(), "bytes 6-10/11"),
        (
            "bytes=6-99999999999999999999999",
            b"chunk".as_slice(),
            "bytes 6-10/11",
        ),
        ("bytes=-99999999999999999999999", CONTENT, "bytes 0-10/11"),
        ("bytes=, 0-4,", b"first".as_slice(), "bytes 0-4/11"),
    ];
    for (range, bytes, content_range) in ranges {
        let request = fixture.get(FIRST, CONTENT).header(header::RANGE, range);
        assert_chunk(
            fixture.send(request).await?,
            bytes,
            digest(CONTENT),
            Some(content_range),
        )
        .await?;
    }
    let records = fixture.server.requests();
    assert_eq!(records.len(), ranges.len());
    for (record, (range, _, _)) in records.iter().zip(ranges) {
        assert_eq!(record.range.len(), 1);
        assert_eq!(
            record.range.first().and_then(|value| value.to_str().ok()),
            Some(range)
        );
    }
    Ok(())
}

#[tokio::test]
async fn rejects_unsatisfiable_multiple_and_malformed_ranges() -> TestResult {
    let fixture = Fixture::start(vec![]).await?;
    let mut requests: Vec<_> = [
        "bytes= 0-4",
        "bytes=\t0-4",
        "bytes=11-",
        "bytes=-0",
        "bytes=3-2",
        "bytes=0-1,4-5",
        "bytes=0-4junk",
        "bytes=, ,",
        "items=0-1",
    ]
    .into_iter()
    .map(|range| fixture.get(FIRST, CONTENT).header(header::RANGE, range))
    .collect();
    requests.push(
        fixture
            .get(FIRST, CONTENT)
            .header(header::RANGE, "bytes=0-1")
            .header(header::RANGE, "bytes=2-3"),
    );
    for request in requests {
        let response = fixture.send(request).await?;
        assert_eq!(
            header_text(&response, header::CONTENT_RANGE),
            Some("bytes */11")
        );
        assert_error(
            response,
            StatusCode::RANGE_NOT_SATISFIABLE,
            Code::out_of_range,
            None,
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn rejects_invalid_tickets_and_out_of_scope_requests_in_wire_order() -> TestResult {
    assert_eq!(bearer_header(&[0xfb, 0xff]), "Bearer -_8");
    let fixture = Fixture::start(vec![]).await?;
    let key = SigningKey::from_seed(&[1; 32]);
    let other_key = SigningKey::from_seed(&[2; 32]);
    let keys = accepted(&key)?;
    let wrong_key = issue(&accepted(&other_key)?, &other_key, &[FIRST], NOW, SUBJECT)?;
    let expired = issue(
        &keys,
        &key,
        &[FIRST],
        Time {
            seconds: NOW.seconds - i64::from(ticket::MIN_ISSUED_TTL_SECONDS),
            nanos: 0,
        },
        SUBJECT,
    )?;
    let scoped = issue(&keys, &key, &[FIRST], NOW, SUBJECT)?;
    let auth_cases = [
        (None, None),
        (Some("Basic AA"), None),
        (Some("Bearer AA=="), None),
        (Some("Bearer AB"), None),
        (Some(wrong_key.as_str()), None),
        (Some(expired.as_str()), Some(ErrorReason::TicketExpired)),
    ];
    let first_path = path(FIRST, CONTENT);
    for (authorization, reason) in auth_cases {
        let mut request = fixture.request(&first_path);
        if let Some(value) = authorization {
            request = request.header(header::AUTHORIZATION, value);
        }
        assert_error(
            fixture.send(request).await?,
            StatusCode::UNAUTHORIZED,
            Code::unauthenticated,
            reason,
        )
        .await?;
    }
    for (request, status, code, reason) in [
        (
            fixture
                .get(FIRST, CONTENT)
                .header(header::AUTHORIZATION, fixture.authorization.as_str()),
            StatusCode::UNAUTHORIZED,
            Code::unauthenticated,
            None,
        ),
        (
            fixture
                .request(&path(SECOND, OTHER))
                .header(header::AUTHORIZATION, scoped.as_str()),
            StatusCode::FORBIDDEN,
            Code::permission_denied,
            Some(ErrorReason::TicketScope),
        ),
        (
            fixture.get(FIRST, OTHER),
            StatusCode::NOT_FOUND,
            Code::not_found,
            None,
        ),
        (
            fixture.request(&format!("{PREFIX}/depot/v2/invalid/invalid")),
            StatusCode::UNAUTHORIZED,
            Code::unauthenticated,
            None,
        ),
    ] {
        assert_error(fixture.send(request).await?, status, code, reason).await?;
    }
    let records = fixture.server.requests();
    let subjects: Vec<_> = records
        .iter()
        .map(|record| record.ticket_subject.as_deref())
        .collect();
    assert_eq!(
        subjects,
        [
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(SUBJECT),
            Some(SUBJECT),
            None
        ]
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_checks_method_before_parsing_identifiers_and_credentials() -> TestResult {
    let fixture = Fixture::start(vec![]).await?;
    let malformed = format!("{PREFIX}/depot/v2/invalid/invalid");
    let response = fixture
        .send(fixture.request(&malformed).method(Method::POST))
        .await?;
    assert_eq!(header_text(&response, header::ALLOW), Some("GET"));
    assert_error(
        response,
        StatusCode::METHOD_NOT_ALLOWED,
        Code::unimplemented,
        None,
    )
    .await?;
    let uppercase = format!("{PREFIX}/depot/v2/{}/{}", "AA".repeat(32), "BB".repeat(32));
    for invalid in [
        malformed,
        uppercase,
        format!("{}?anything", path(FIRST, CONTENT)),
    ] {
        let request = fixture
            .request(&invalid)
            .header(header::AUTHORIZATION, fixture.authorization.as_str());
        assert_error(
            fixture.send(request).await?,
            StatusCode::NOT_FOUND,
            Code::not_found,
            None,
        )
        .await?;
    }
    let records = fixture.server.requests();
    assert_eq!(
        records.first().map(|record| &record.method),
        Some(&Method::POST)
    );
    assert_eq!(
        records
            .first()
            .and_then(|record| record.ticket_subject.as_ref()),
        None
    );
    Ok(())
}

#[tokio::test]
async fn stall_leaves_the_body_pending_until_the_client_deadline() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::Stall)]).await?;
    let response = fixture.get_first().await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_text(&response, header::CONTENT_LENGTH), Some("11"));
    assert!(
        timeout(Duration::from_millis(25), response.into_body().collect())
            .await
            .is_err()
    );
    fixture.assert_recovered().await
}

#[tokio::test]
async fn stall_survives_client_half_close_until_released() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::Stall)]).await?;
    let mut socket = fixture.raw_get_first().await?;
    socket.shutdown().await?;
    let mut reader = BufReader::new(socket);
    timeout(DEADLINE, async {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let mut status = line.split_ascii_whitespace();
        assert_eq!(status.next(), Some("HTTP/1.1"));
        assert_eq!(status.next(), Some("200"));
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "missing response headers",
                ));
            }
            if line == "\r\n" {
                return Ok(());
            }
        }
    })
    .await??;
    assert!(
        timeout(Duration::from_millis(25), reader.read(&mut [0]))
            .await
            .is_err()
    );
    fixture.server.release_stalls();
    assert_eq!(timeout(DEADLINE, reader.read(&mut [0])).await??, 0);
    fixture.assert_recovered().await
}

#[tokio::test]
async fn reset_aborts_the_tcp_connection() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::Reset)]).await?;
    let mut socket = fixture.raw_get_first().await?;
    let result = timeout(DEADLINE, socket.read(&mut [0])).await?;
    assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::ConnectionReset));
    fixture.assert_recovered().await
}

#[tokio::test]
async fn truncation_sends_a_prefix_then_fails_the_body_transfer() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::Truncate)]).await?;
    let response = fixture.get_first().await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_text(&response, header::CONTENT_LENGTH), Some("11"));
    let mut body = response.into_body();
    let mut observed = Vec::new();
    let mut failed = false;
    while let Some(frame) = timeout(DEADLINE, body.frame()).await? {
        match frame {
            Ok(frame) => {
                if let Some(bytes) = frame.data_ref() {
                    observed.extend_from_slice(bytes);
                }
            }
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert_eq!(observed.as_slice(), b"first chun");
    assert!(failed);
    fixture.assert_recovered().await
}

#[tokio::test]
async fn overlong_body_delivers_an_extra_byte() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::Overlong)]).await?;
    let response = fixture.get_first().await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_text(&response, header::CONTENT_LENGTH), Some("12"));
    assert_eq!(body(response).await?.as_ref(), b"first chunk\0");
    fixture.assert_recovered().await
}

#[tokio::test]
async fn bit_flip_keeps_length_but_changes_the_chunk_hash() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::BitFlip)]).await?;
    let response = fixture.get_first().await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_text(&response, header::CONTENT_LENGTH), Some("11"));
    let etag = header_text(&response, header::ETAG).map(str::to_owned);
    let damaged = body(response).await?;
    assert_eq!(damaged.as_ref(), b"girst chunk");
    assert_ne!(digest(&damaged), digest(CONTENT));
    let recovered = fixture.get_first().await?;
    assert_eq!(header_text(&recovered, header::ETAG), etag.as_deref());
    assert_chunk(recovered, CONTENT, digest(CONTENT), None).await
}

#[tokio::test]
async fn scripted_statuses_include_wire_errors_and_retry_hints() -> TestResult {
    use {Code::*, StatusCode as S, StatusFault as F};
    let cases = [
        (F::Unauthorized, S::UNAUTHORIZED, unauthenticated, None),
        (
            F::Forbidden,
            S::FORBIDDEN,
            permission_denied,
            Some(ErrorReason::TicketScope),
        ),
        (F::NotFound, S::NOT_FOUND, not_found, None),
        (
            F::LibraryChanged,
            S::CONFLICT,
            aborted,
            Some(ErrorReason::LibraryChanged),
        ),
        (
            F::RateLimited,
            S::TOO_MANY_REQUESTS,
            resource_exhausted,
            Some(ErrorReason::RateLimited),
        ),
        (F::Internal, S::INTERNAL_SERVER_ERROR, internal, None),
        (
            F::InsufficientStorage,
            S::INSUFFICIENT_STORAGE,
            resource_exhausted,
            None,
        ),
    ];
    let rules = cases
        .iter()
        .enumerate()
        .map(|(index, case)| on_request(index + 1, Fault::Status(case.0)))
        .collect();
    let fixture = Fixture::start(rules).await?;
    for (index, (fault, status, code, reason)) in cases.into_iter().enumerate() {
        let response = fixture.get_first().await?;
        let retry = (fault == F::RateLimited).then_some("7");
        assert_eq!(header_text(&response, header::RETRY_AFTER), retry);
        let error = assert_error(response, status, code, reason).await?;
        if fault == F::RateLimited {
            assert_eq!(error.info().map(|info| info.retry_after_seconds), Some(7));
        }
        if fault == F::Internal {
            let id = error
                .info()
                .and_then(|info| info.metadata.get("request_id"))
                .map(String::as_str);
            assert_eq!(id, Some(format!("{:016x}", index + 1).as_str()));
        }
    }
    fixture.assert_recovered().await
}

#[tokio::test]
async fn startup_and_throttling_503s_follow_depot_order() -> TestResult {
    let fixture = Fixture::start(vec![
        on_request(1, Fault::Status(StatusFault::ServerStarting)),
        on_request(2, Fault::Status(StatusFault::RateLimitedUnavailable)),
        on_request(3, Fault::Status(StatusFault::RateLimitedUnavailable)),
    ])
    .await?;
    let response = fixture
        .send(
            fixture
                .request(&format!("{PREFIX}/depot/v2/invalid/invalid"))
                .method(Method::POST),
        )
        .await?;
    assert_eq!(header_text(&response, header::RETRY_AFTER), Some("7"));
    assert_error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        Code::unavailable,
        Some(ErrorReason::ServerStarting),
    )
    .await?;

    let response = fixture.send(fixture.request(&path(FIRST, CONTENT))).await?;
    assert_error(
        response,
        StatusCode::UNAUTHORIZED,
        Code::unauthenticated,
        None,
    )
    .await?;

    let response = fixture.get_first().await?;
    assert_eq!(header_text(&response, header::RETRY_AFTER), Some("7"));
    let throttled = assert_error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        Code::unavailable,
        Some(ErrorReason::RateLimited),
    )
    .await?;
    assert_eq!(
        throttled.info().map(|info| info.retry_after_seconds),
        Some(7)
    );
    fixture.assert_recovered().await
}

#[tokio::test]
async fn redirect_points_outside_the_allowed_depot_route() -> TestResult {
    let fixture = Fixture::start(vec![on_request(1, Fault::ForbiddenRedirect)]).await?;
    let response = fixture.get_first().await?;
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        header_text(&response, header::LOCATION),
        Some("/outside-depot")
    );
    assert!(body(response).await?.is_empty());
    assert_eq!(fixture.server.requests().len(), 1);
    fixture.assert_recovered().await
}

#[tokio::test]
async fn faults_are_one_shot_and_chunk_rules_wait_for_their_chunk() -> TestResult {
    let fixture = Fixture::start(vec![
        on_request(1, Fault::Reset),
        on_request(2, Fault::Status(StatusFault::NotFound)),
        on_request(4, Fault::Status(StatusFault::RateLimitedUnavailable)),
        Rule {
            trigger: Trigger::Chunk(digest(OTHER)),
            fault: Fault::Status(StatusFault::LibraryChanged),
        },
        Rule {
            trigger: Trigger::Chunk(digest(OTHER)),
            fault: Fault::Status(StatusFault::Forbidden),
        },
    ])
    .await?;
    let rejected = fixture.send(fixture.request(&path(SECOND, OTHER))).await?;
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(fixture.get_first().await?.status(), StatusCode::NOT_FOUND);
    fixture.assert_recovered().await?;
    for status in [
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::CONFLICT,
        StatusCode::FORBIDDEN,
    ] {
        let response = fixture.send(fixture.get(SECOND, OTHER)).await?;
        assert_eq!(response.status(), status);
    }
    let response = fixture.send(fixture.get(SECOND, OTHER)).await?;
    assert_chunk(response, OTHER, digest(OTHER), None).await
}

#[tokio::test]
async fn manifest_chunk_rule_targets_only_one_concurrent_request_for_shared_bytes() -> TestResult {
    let chunk = digest(SHARED);
    let fixture = Fixture::start(vec![Rule {
        trigger: Trigger::ManifestChunk {
            manifest: SECOND,
            chunk,
            subject: Some(SUBJECT.into()),
        },
        fault: Fault::Status(StatusFault::LibraryChanged),
    }])
    .await?;
    let key = SigningKey::from_seed(&[1; 32]);
    let other_ticket = issue(&accepted(&key)?, &key, &[SECOND], NOW, OTHER_SUBJECT)?;
    let other_subject = fixture
        .send(
            fixture
                .request(&path(SECOND, SHARED))
                .header(header::AUTHORIZATION, other_ticket.as_str()),
        )
        .await?;
    assert_chunk(other_subject, SHARED, chunk, None).await?;
    let other_manifest = fixture.send(fixture.get(FIRST, SHARED)).await?;
    assert_chunk(other_manifest, SHARED, chunk, None).await?;

    let (other_manifest, targeted) = tokio::join!(
        fixture.send(fixture.get(FIRST, SHARED)),
        fixture.send(fixture.get(SECOND, SHARED)),
    );
    assert_chunk(other_manifest?, SHARED, chunk, None).await?;
    assert_error(
        targeted?,
        StatusCode::CONFLICT,
        Code::aborted,
        Some(ErrorReason::LibraryChanged),
    )
    .await?;
    let retry = fixture.send(fixture.get(SECOND, SHARED)).await?;
    assert_chunk(retry, SHARED, chunk, None).await
}
