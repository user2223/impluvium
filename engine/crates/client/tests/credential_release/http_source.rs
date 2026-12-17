// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    future,
    net::{Ipv4Addr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use connectrpc::{AnyMessage, CodecFormat};
use impluvium_client::{
    credentials::{Context, Ticket},
    error::Reason,
    http::Http,
    release::Payload,
    rpc::{Error, Settings},
    source::{HttpSource, TicketRenewal, Timeouts},
    transport::{BaseUrl, Method},
    trust::{self, Platform, Tls},
};
use impluvium_engine::{
    operation::CancellationToken,
    source::{ChunkRequest, PermanentReason, RetryReason, Source, SourceError},
};
use impluvium_protocol::{
    api::{Codec, trust::ClientVersion},
    hash::Algorithm,
    keys::{DepotTicket, KeyInput, SigningKey, TicketStatus},
    proto::impluvium::{
        signed::v1::KeyRole,
        v2::{
            DepotEndpoint, OpenDownloadRequest, OpenDownloadResponse, RefreshTicketRequest,
            RefreshTicketResponse,
        },
    },
    ticket::{self, AcceptanceSet, Issue, Time},
};
use impluvium_testkit::depot::{self, Fault, Rule, StatusFault, Trigger};
use tokio::time::timeout;

use super::{
    DEADLINE, INSTANCE, Server, Source as ApiCredentials, TOKEN, assert_discovery, discovery,
    discovery_response, download_descriptor, pin, response, run,
};

const MANIFEST: [u8; 32] = [7; 32];
const CHUNK: &[u8] = b"bounded depot payload";
const SUBJECT: &str = "00000000-0000-4000-8000-000000000002";
const RENEWED_SUBJECT: &str = "00000000-0000-4000-8000-000000000003";
const NOW: Time = Time {
    seconds: 1000,
    nanos: 0,
};

#[derive(Clone, Copy)]
enum OnRenew {
    Api,
    Reopen,
    CredentialsRequired,
    Wait,
    Unexpected,
}

struct Renewal {
    settings: Settings,
    http: Http,
    calls: Arc<AtomicUsize>,
    action: OnRenew,
}

impl TicketRenewal for Renewal {
    async fn renew(
        &self,
        context: &mut Context,
        _: &CancellationToken,
    ) -> Result<Ticket, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.action {
            OnRenew::Api => {}
            OnRenew::Reopen => {
                return Ok(open_ticket(&self.http, &self.settings, context).await);
            }
            OnRenew::CredentialsRequired => return Err(SourceError::CredentialRenewalNeeded),
            OnRenew::Wait => return future::pending().await,
            OnRenew::Unexpected => panic!("unexpected renewal"),
        }
        let mut connection = self
            .http
            .credential_connection(self.settings.clone(), context)
            .unwrap();
        connection
            .verify(ClientVersion::default(), &[])
            .await
            .unwrap();
        let request = RefreshTicketRequest {
            version_id: INSTANCE.into(),
            ..Default::default()
        }
        .encode(CodecFormat::Json)
        .unwrap();
        let reply = connection
            .rpc(
                Method::RefreshTicket,
                Codec::Json,
                &mut ApiCredentials::default(),
                |token| {
                    Ok(Payload::AccessToken {
                        token: token.unwrap(),
                        body: request,
                    })
                },
            )
            .await
            .unwrap();
        Ok(connection.refresh_response(&reply).unwrap().1.unwrap())
    }
}

fn request() -> ChunkRequest {
    ChunkRequest {
        manifest_id: MANIFEST,
        chunk_id: Algorithm::Sha256.digest(CHUNK),
        algorithm: Algorithm::Sha256,
        length: CHUNK.len() as u64,
    }
}

fn depot_reply(endpoints: &[String], ticket: Vec<u8>) -> Vec<u8> {
    let body = OpenDownloadResponse {
        descriptor: download_descriptor(MANIFEST).to_vec(),
        ticket,
        manifest_ids: vec![MANIFEST.to_vec()],
        depot_endpoints: endpoints
            .iter()
            .enumerate()
            .map(|(index, base_url)| DepotEndpoint {
                base_url: base_url.clone(),
                priority: index as u32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
    .encode(CodecFormat::Json)
    .unwrap();
    response(200, "application/json", &body)
}

fn refresh_reply(ticket: Vec<u8>, manifest: [u8; 32]) -> Vec<u8> {
    let body = RefreshTicketResponse {
        ticket,
        manifest_ids: vec![manifest.to_vec()],
        ..Default::default()
    }
    .encode(CodecFormat::Json)
    .unwrap();
    response(200, "application/json", &body)
}

async fn open_ticket(http: &Http, settings: &Settings, context: &mut Context) -> Ticket {
    let mut connection = http
        .credential_connection(settings.clone(), context)
        .unwrap();
    connection
        .verify(ClientVersion::default(), &[])
        .await
        .unwrap();
    let request = OpenDownloadRequest {
        version_id: INSTANCE.into(),
        ..Default::default()
    }
    .encode(CodecFormat::Json)
    .unwrap();
    let reply = connection
        .rpc(
            Method::OpenDownload,
            Codec::Json,
            &mut ApiCredentials::default(),
            |token| {
                Ok(Payload::AccessToken {
                    token: token.unwrap(),
                    body: request,
                })
            },
        )
        .await
        .unwrap();
    connection
        .download_response(&reply, INSTANCE, Some(INSTANCE))
        .unwrap()
        .1
        .unwrap()
}

struct Api {
    server: Server,
    renewals: Arc<AtomicUsize>,
}

impl Api {
    async fn start(
        endpoint: &str,
        ticket: Vec<u8>,
        action: OnRenew,
        refresh: Option<Vec<u8>>,
    ) -> (Self, HttpSource<Renewal>) {
        let mut scripts = vec![vec![
            discovery_response(&discovery()),
            depot_reply(&[endpoint.into()], ticket),
        ]];
        if let Some(reply) = refresh {
            scripts.push(vec![discovery_response(&discovery()), reply]);
        }
        let server = Server::new(scripts);
        let (source, renewals) = source_for(&server, server.http(), action).await;
        source
            .set_allowed_origins(vec![BaseUrl::parse(endpoint).unwrap().origin()])
            .await
            .unwrap();
        (Self { server, renewals }, source)
    }

    async fn finish(self, expected_renewals: usize, expected_api_refreshes: usize) {
        assert_eq!(self.renewals.load(Ordering::SeqCst), expected_renewals);
        self.server.assert_connections(1 + expected_api_refreshes);
        let logs = self.server.finish_async().await;
        assert_eq!(logs.len(), 1 + expected_api_refreshes);
        let authorization = format!("Bearer {TOKEN}");
        for (index, records) in logs.iter().enumerate() {
            let route = if index == 0 {
                Method::OpenDownload
            } else {
                Method::RefreshTicket
            };
            assert_eq!(records.len(), 2);
            assert_discovery(&records[0]);
            assert!(records[1].head.starts_with(&format!(
                "post /prefix/api/v2/{} ",
                route.route().to_ascii_lowercase()
            )));
            assert_eq!(
                records[1].header_values("authorization"),
                [authorization.as_str()]
            );
        }
    }
}

async fn source_for(
    server: &Server,
    http: Http,
    action: OnRenew,
) -> (HttpSource<Renewal>, Arc<AtomicUsize>) {
    let settings = Settings::new(server.base.clone());
    let mut context = Context::new(server.base.clone(), pin());
    let ticket = open_ticket(&http, &settings, &mut context).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let renewal = Renewal {
        http: http.clone(),
        settings: settings.clone(),
        calls: calls.clone(),
        action,
    };
    (
        HttpSource::new(http, settings, context, ticket, renewal).unwrap(),
        calls,
    )
}

struct Depot {
    server: depot::Server,
    initial: Vec<u8>,
    renewed: Vec<u8>,
}

impl Depot {
    async fn start(faults: impl IntoIterator<Item = Fault>, expired: bool) -> Self {
        let key = SigningKey::<DepotTicket>::from_seed(&[1; 32]);
        let keys = AcceptanceSet::new(
            1,
            &[KeyInput {
                public_key: &key.public_key(),
                role: KeyRole::DepotTicket,
                ticket_status: Some(TicketStatus::Current),
            }],
        )
        .unwrap();
        let issue = |subject, now| {
            ticket::issue(
                Issue {
                    audience: INSTANCE,
                    subject,
                    user_id: INSTANCE,
                    manifest_ids: &[MANIFEST],
                    now,
                    lifetime_seconds: ticket::MIN_ISSUED_TTL_SECONDS,
                },
                &keys,
                &key,
            )
            .unwrap()
        };
        let issued = if expired {
            Time {
                seconds: 1,
                nanos: 0,
            }
        } else {
            NOW
        };
        let initial = issue(SUBJECT, issued);
        let renewed = issue(RENEWED_SUBJECT, NOW);
        let server = depot::Server::start(depot::Config {
            audience: INSTANCE.into(),
            keys,
            now: NOW,
            path_prefix: "/fixture".into(),
            manifests: [(
                MANIFEST,
                [(request().chunk_id, Bytes::from_static(CHUNK))].into(),
            )]
            .into(),
            faults: faults
                .into_iter()
                .enumerate()
                .map(|(index, fault)| Rule {
                    trigger: Trigger::Request(index + 1),
                    fault,
                })
                .collect(),
        })
        .await
        .unwrap();
        Self {
            server,
            initial,
            renewed,
        }
    }
}

fn retry(reason: RetryReason, seconds: Option<u64>) -> SourceError {
    SourceError::Retryable {
        reason,
        delay: seconds.map(Duration::from_secs),
    }
}

#[test]
fn scripted_faults_map_and_valid_bytes_recover() {
    use Fault::{BitFlip, ForbiddenRedirect, Overlong, Reset, Status, Truncate};
    use StatusFault::{
        Forbidden, InsufficientStorage, Internal, NotFound, RateLimited, RateLimitedUnavailable,
        ServerStarting,
    };

    run(async {
        let cases = [
            (
                Status(ServerStarting),
                retry(RetryReason::ServerStarting, Some(7)),
            ),
            (Status(Forbidden), SourceError::ReopenDownload),
            (Status(NotFound), SourceError::NotFound),
            (
                Status(RateLimited),
                retry(RetryReason::RateLimited, Some(7)),
            ),
            (
                Status(RateLimitedUnavailable),
                retry(RetryReason::RateLimited, Some(7)),
            ),
            (Status(Internal), retry(RetryReason::Unavailable, None)),
            (
                Status(InsufficientStorage),
                retry(RetryReason::Unavailable, None),
            ),
            (Reset, retry(RetryReason::Connection, None)),
            (Truncate, retry(RetryReason::LengthMismatch, None)),
            (Overlong, retry(RetryReason::LengthMismatch, None)),
            (
                ForbiddenRedirect,
                SourceError::Permanent(PermanentReason::RedirectDenied),
            ),
        ];
        let faults = cases.map(|(fault, _)| fault).into_iter().chain([BitFlip]);
        let depot = Depot::start(faults, false).await;
        let (api, source) = Api::start(
            &depot.server.base_url(),
            depot.initial,
            OnRenew::Unexpected,
            None,
        )
        .await;
        let cancel = CancellationToken::new();
        for (fault, error) in cases {
            assert_eq!(
                source.fetch(request(), &cancel).await,
                Err(error),
                "{fault:?}"
            );
        }
        let mut flipped = CHUNK.to_vec();
        flipped[0] ^= 1;
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), flipped);
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
        let wrong_length = ChunkRequest {
            length: request().length + 1,
            ..request()
        };
        assert_eq!(
            source.fetch(wrong_length, &cancel).await,
            Err(retry(RetryReason::LengthMismatch, None))
        );
        api.finish(0, 0).await;
    });
}

#[test]
fn checked_depot_library_change_stops_later_fetches() {
    run(async {
        let depot = Depot::start([Fault::Status(StatusFault::LibraryChanged)], false).await;
        let (api, source) = Api::start(
            &depot.server.base_url(),
            depot.initial,
            OnRenew::Unexpected,
            None,
        )
        .await;
        let cancel = CancellationToken::new();
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::LibraryChanged)
        );
        let requests = depot.server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::LibraryChanged)
        );
        assert_eq!(depot.server.requests(), requests);
        api.finish(0, 0).await;
    });
}

#[test]
fn expired_ticket_renews_once_and_updated_ticket_is_reused() {
    run(async {
        let depot = Depot::start([], true).await;
        let (api, source) = Api::start(
            &depot.server.base_url(),
            depot.initial,
            OnRenew::Api,
            Some(refresh_reply(depot.renewed, MANIFEST)),
        )
        .await;
        let cancel = CancellationToken::new();
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
        let records = depot.server.requests();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].ticket_subject, None);
        for record in &records[1..] {
            assert_eq!(record.ticket_subject.as_deref(), Some(RENEWED_SUBJECT));
            assert!(record.range.is_empty());
        }
        api.finish(1, 1).await;
    });
}

#[test]
fn second_unauthorized_requests_ticket_renewal_without_a_third_get() {
    run(async {
        let depot = Depot::start([Fault::Status(StatusFault::Unauthorized); 2], false).await;
        let (api, source) = Api::start(
            &depot.server.base_url(),
            depot.initial,
            OnRenew::Api,
            Some(refresh_reply(depot.renewed, MANIFEST)),
        )
        .await;
        assert_eq!(
            source.fetch(request(), &CancellationToken::new()).await,
            Err(SourceError::TicketRenewalNeeded)
        );
        let records = depot.server.requests();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].ticket_subject.as_deref(), Some(SUBJECT));
        assert_eq!(records[1].ticket_subject.as_deref(), Some(RENEWED_SUBJECT));
        api.finish(1, 1).await;
    });
}

#[test]
fn renewal_propagates_credential_requirement_and_rejects_a_changed_manifest_set() {
    run(async {
        for error in [
            SourceError::CredentialRenewalNeeded,
            SourceError::LibraryChanged,
        ] {
            let depot = Depot::start([Fault::Status(StatusFault::Unauthorized)], false).await;
            let (action, reply, api_refreshes) = if error == SourceError::LibraryChanged {
                (OnRenew::Api, Some(refresh_reply(depot.renewed, [8; 32])), 1)
            } else {
                (OnRenew::CredentialsRequired, None, 0)
            };
            let (api, source) =
                Api::start(&depot.server.base_url(), depot.initial, action, reply).await;
            assert_eq!(
                source.fetch(request(), &CancellationToken::new()).await,
                Err(error)
            );
            if error == SourceError::LibraryChanged {
                assert_eq!(
                    source.fetch(request(), &CancellationToken::new()).await,
                    Err(SourceError::LibraryChanged)
                );
            }
            assert_eq!(depot.server.requests().len(), 1);
            api.finish(1, api_refreshes).await;
        }
    });
}

#[test]
fn reopened_ticket_is_not_sent_to_the_previous_depot() {
    run(async {
        let old = Depot::start([Fault::Status(StatusFault::Unauthorized)], false).await;
        let new = Depot::start([], false).await;
        let api = Server::new(vec![
            vec![
                discovery_response(&discovery()),
                depot_reply(&[old.server.base_url()], old.initial),
            ],
            vec![
                discovery_response(&discovery()),
                depot_reply(&[new.server.base_url()], new.renewed),
            ],
        ]);
        let (source, renewals) = source_for(&api, api.http(), OnRenew::Reopen).await;
        source
            .set_allowed_origins(
                [&old.server, &new.server]
                    .map(|depot| BaseUrl::parse(&depot.base_url()).unwrap().origin())
                    .into(),
            )
            .await
            .unwrap();
        assert_eq!(
            source.fetch(request(), &CancellationToken::new()).await,
            Err(SourceError::ReopenDownload)
        );
        assert_eq!(renewals.load(Ordering::SeqCst), 1);
        let requests = old.server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].ticket_subject.as_deref(), Some(SUBJECT));
        assert!(new.server.requests().is_empty());
        api.assert_connections(2);
        for records in api.finish_async().await {
            assert_eq!(records.len(), 2);
            assert_discovery(&records[0]);
            assert!(
                records[1]
                    .head
                    .starts_with("post /prefix/api/v2/impluvium.v2.downloadservice/opendownload ")
            );
        }
    });
}

#[test]
fn deadlines_distinguish_connection_final_head_and_body_stalls() {
    run(async {
        let short = Duration::from_millis(100);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        for (scheme, reason, timeouts) in [
            (
                "https",
                RetryReason::ConnectTimeout,
                Timeouts {
                    connect: short,
                    ..Timeouts::default()
                },
            ),
            (
                "http",
                RetryReason::HeaderTimeout,
                Timeouts {
                    header: short,
                    ..Timeouts::default()
                },
            ),
        ] {
            let (api, source) = Api::start(
                &format!("{scheme}://{addr}"),
                b"ticket".to_vec(),
                OnRenew::Unexpected,
                None,
            )
            .await;
            let source = source.with_timeouts(timeouts);
            assert_eq!(
                timeout(DEADLINE, source.fetch(request(), &CancellationToken::new()))
                    .await
                    .unwrap(),
                Err(retry(reason, None))
            );
            api.finish(0, 0).await;
        }
        let depot = Depot::start([Fault::Stall], false).await;
        let (api, source) = Api::start(
            &depot.server.base_url(),
            depot.initial,
            OnRenew::Unexpected,
            None,
        )
        .await;
        let source = source.with_timeouts(Timeouts {
            idle: short,
            ..Timeouts::default()
        });
        let cancel = CancellationToken::new();
        assert_eq!(
            timeout(DEADLINE, source.fetch(request(), &cancel))
                .await
                .unwrap(),
            Err(retry(RetryReason::IdleTimeout, None))
        );
        depot.server.release_stalls();
        let source = source.with_timeouts(Timeouts::default());
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
        api.finish(0, 0).await;
    });
}

#[test]
fn cancellation_stops_a_pending_renewal() {
    run(async {
        let depot = Depot::start([Fault::Status(StatusFault::Unauthorized)], false).await;
        let (api, source) =
            Api::start(&depot.server.base_url(), depot.initial, OnRenew::Wait, None).await;
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            source.fetch(request(), &cancelled).await,
            Err(SourceError::Cancelled)
        );
        assert!(depot.server.requests().is_empty());

        let cancel = CancellationToken::new();
        let (result, ()) = timeout(DEADLINE, async {
            tokio::join!(source.fetch(request(), &cancel), async {
                while api.renewals.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
                cancel.cancel();
            })
        })
        .await
        .unwrap();
        assert_eq!(result, Err(SourceError::Cancelled));
        assert_eq!(
            source
                .fetch(request(), &CancellationToken::new())
                .await
                .unwrap(),
            CHUNK
        );
        api.finish(1, 0).await;
    });
}

#[test]
fn origin_allowlist_and_redirects_precede_ticket_release() {
    run(async {
        let refused = Server::new(vec![]);
        let target = format!(
            "{}{}",
            refused.base.serialized(),
            depot::chunk_path(MANIFEST, request().chunk_id)
        );
        let redirect =
            format!("HTTP/1.1 307 Test\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n");
        let depot = Server::new(vec![vec![redirect.into_bytes()]]);
        let ticket = b"depot-only-ticket".to_vec();
        let api = Server::new(vec![vec![
            discovery_response(&discovery()),
            depot_reply(
                &[depot.base.serialized(), refused.base.serialized()],
                ticket.clone(),
            ),
        ]]);
        let tls = Tls::new(
            Platform::Linux,
            vec![api.cert.clone(), depot.cert.clone(), refused.cert.clone()],
        )
        .unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
        let (source, renewals) = source_for(&api, http, OnRenew::Unexpected).await;
        let cancel = CancellationToken::new();

        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::Permanent(PermanentReason::InvalidRequest))
        );
        depot.assert_connections(0);
        source
            .set_allowed_origins(vec![depot.base.origin(), refused.base.origin()])
            .await
            .unwrap();
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::Permanent(PermanentReason::RedirectDenied))
        );
        source.set_allowed_origins(vec![]).await.unwrap();
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::Permanent(PermanentReason::InvalidRequest))
        );
        refused.assert_connections(0);
        depot.assert_connections(1);
        let logs = depot.finish_async().await;
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].len(), 1);
        assert_eq!(
            logs[0][0].header_values("authorization"),
            [depot::bearer_header(&ticket).as_str()]
        );
        Api {
            server: api,
            renewals,
        }
        .finish(0, 0)
        .await;
        refused.finish_async().await;
    });
}

#[test]
fn same_origin_redirect_preserves_the_chunk_path_binding() {
    run(async {
        let chunk_path = depot::chunk_path(MANIFEST, request().chunk_id);
        let redirect = format!(
            "HTTP/1.1 307 Test\r\nLocation: /another{chunk_path}\r\nContent-Length: 0\r\n\r\n"
        );
        let depot = Server::new(vec![
            vec![redirect.into_bytes()],
            vec![response(200, "application/octet-stream", CHUNK)],
        ]);
        let first = depot.base.serialized();
        let next = format!("{}/another", first.trim_end_matches("/prefix"));
        let ticket = b"depot-only-ticket".to_vec();
        let api = Server::new(vec![vec![
            discovery_response(&discovery()),
            depot_reply(&[first, next], ticket.clone()),
        ]]);
        let tls = Tls::new(Platform::Linux, vec![api.cert.clone(), depot.cert.clone()]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
        let (source, renewals) = source_for(&api, http, OnRenew::Unexpected).await;
        source
            .set_allowed_origins(vec![depot.base.origin()])
            .await
            .unwrap();

        assert_eq!(
            source
                .fetch(request(), &CancellationToken::new())
                .await
                .unwrap(),
            CHUNK
        );
        depot.assert_connections(2);
        let logs = depot.finish_async().await;
        assert_eq!(logs.len(), 2);
        let authorization = depot::bearer_header(&ticket);
        for (records, prefix) in logs.iter().zip(["/prefix", "/another"]) {
            assert_eq!(records.len(), 1);
            assert!(
                records[0]
                    .head
                    .starts_with(&format!("get {prefix}{chunk_path} "))
            );
            assert_eq!(
                records[0].header_values("authorization"),
                [authorization.as_str()]
            );
        }
        Api {
            server: api,
            renewals,
        }
        .finish(0, 0)
        .await;
    });
}

#[test]
fn chunk_redirect_without_location_stops_after_one_request() {
    run(async {
        let depot = Server::new(vec![vec![
            b"HTTP/1.1 307 Test\r\nContent-Length: 0\r\n\r\n".to_vec(),
        ]]);
        let ticket = b"depot-only-ticket";
        let api = Server::new(vec![vec![
            discovery_response(&discovery()),
            depot_reply(&[depot.base.serialized()], ticket.to_vec()),
        ]]);
        let tls = Tls::new(Platform::Linux, vec![api.cert.clone(), depot.cert.clone()]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
        let (source, renewals) = source_for(&api, http, OnRenew::Unexpected).await;
        source
            .set_allowed_origins(vec![depot.base.origin()])
            .await
            .unwrap();
        assert_eq!(
            source.fetch(request(), &CancellationToken::new()).await,
            Err(SourceError::Permanent(PermanentReason::RedirectDenied))
        );
        depot.assert_connections(1);
        let logs = depot.finish_async().await;
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].len(), 1);
        assert_eq!(
            logs[0][0].header_values("authorization"),
            [depot::bearer_header(ticket).as_str()]
        );
        Api {
            server: api,
            renewals,
        }
        .finish(0, 0)
        .await;
    });
}

#[test]
fn retry_hints_and_malformed_error_bodies_follow_the_response_rules() {
    run(async {
        const RATE_LIMITED: &[u8] =
            br#"{"code":"unavailable","details":[{"type":"impluvium.v2.ErrorInfo","value":"CBMYBw=="}]}"#;
        let with_invalid_hint = format!(
            "HTTP/1.1 503 Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 86401\r\n\r\n",
            RATE_LIMITED.len(),
        );
        let scripts = [
            (
                response(408, "text/html", b"timeout"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(425, "text/html", b"too early"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(500, "application/json", b"{"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(501, "text/html", b"not implemented"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(502, "text/html", b"bad gateway"),
                retry(RetryReason::Unavailable, None),
            ),
            (
                response(503, "application/json", b""),
                retry(RetryReason::Unavailable, None),
            ),
            (
                response(504, "application/json", b"{"),
                retry(RetryReason::Unavailable, None),
            ),
            (
                response(505, "text/html", b"unsupported HTTP version"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(507, "application/json", b"{"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                concat!(
                    "HTTP/1.1 500 Test\r\nContent-Type: application/json\r\n",
                    "Content-Length: 1\r\nRetry-After: 600\r\n\r\n{",
                )
                .as_bytes()
                .to_vec(),
                retry(RetryReason::InvalidResponse, Some(600)),
            ),
            (
                [with_invalid_hint.as_bytes(), RATE_LIMITED].concat(),
                retry(RetryReason::RateLimited, Some(7)),
            ),
            (
                response(401, "application/json", b"{"),
                retry(RetryReason::InvalidResponse, None),
            ),
            (
                response(409, "application/json", br#"{"code":"aborted"}"#),
                SourceError::Permanent(PermanentReason::InvalidResponse),
            ),
            (
                response(206, "application/octet-stream", CHUNK),
                retry(RetryReason::InvalidResponse, None),
            ),
        ];
        let depot = Server::new(
            scripts
                .iter()
                .map(|(bytes, _)| vec![bytes.clone()])
                .collect(),
        );
        let api = Server::new(vec![vec![
            discovery_response(&discovery()),
            depot_reply(&[depot.base.serialized()], b"ticket".to_vec()),
        ]]);
        let tls = Tls::new(Platform::Linux, vec![api.cert.clone(), depot.cert.clone()]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
        let (source, renewals) = source_for(&api, http, OnRenew::Unexpected).await;
        source
            .set_allowed_origins(vec![depot.base.origin()])
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        let expected_requests = scripts.len();
        for (_, expected) in scripts {
            assert_eq!(source.fetch(request(), &cancel).await, Err(expected));
        }
        depot.assert_connections(expected_requests);
        let logs = depot.finish_async().await;
        assert_eq!(logs.len(), expected_requests);
        assert!(logs.iter().all(|records| records.len() == 1));
        Api {
            server: api,
            renewals,
        }
        .finish(0, 0)
        .await;
    });
}

#[test]
fn checked_depot_errors_override_http_status() {
    run(async {
        const EXPIRED: &[u8] =
            br#"{"code":"unauthenticated","details":[{"type":"impluvium.v2.ErrorInfo","value":"CA0="}]}"#;
        let depot = Server::new(vec![
            vec![response(
                404,
                "application/json",
                br#"{"code":"unavailable"}"#,
            )],
            vec![response(
                503,
                "application/json",
                br#"{"code":"invalid_argument"}"#,
            )],
            vec![response(503, "application/json", EXPIRED)],
            vec![response(200, "application/octet-stream", CHUNK)],
        ]);
        let initial = b"initial-ticket";
        let renewed = b"renewed-ticket";
        let api = Server::new(vec![
            vec![
                discovery_response(&discovery()),
                depot_reply(&[depot.base.serialized()], initial.to_vec()),
            ],
            vec![
                discovery_response(&discovery()),
                refresh_reply(renewed.to_vec(), MANIFEST),
            ],
        ]);
        let tls = Tls::new(Platform::Linux, vec![api.cert.clone(), depot.cert.clone()]).unwrap();
        let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
        let (source, renewals) = source_for(&api, http, OnRenew::Api).await;
        source
            .set_allowed_origins(vec![depot.base.origin()])
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(retry(RetryReason::Unavailable, None))
        );
        assert_eq!(
            source.fetch(request(), &cancel).await,
            Err(SourceError::Permanent(PermanentReason::InvalidRequest))
        );
        assert_eq!(renewals.load(Ordering::SeqCst), 0);
        assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
        depot.assert_connections(4);
        let logs = depot.finish_async().await;
        assert_eq!(logs.len(), 4);
        let tickets = [initial.as_slice(); 3]
            .into_iter()
            .chain([renewed.as_slice()]);
        for (records, ticket) in logs.iter().zip(tickets) {
            assert_eq!(records.len(), 1);
            assert_eq!(
                records[0].header_values("authorization"),
                [depot::bearer_header(ticket).as_str()]
            );
        }
        Api {
            server: api,
            renewals,
        }
        .finish(1, 1)
        .await;
    });
}

#[test]
fn linux_trust_lock_blocks_source_construction_before_dial_or_renewal() {
    run(async {
        let depot = Server::new(vec![]);
        let mut changed = discovery();
        changed["instanceId"] = serde_json::json!("44444444-4444-4444-4444-444444444444");
        let api = Server::new(vec![
            vec![
                discovery_response(&discovery()),
                depot_reply(&[depot.base.serialized()], b"ticket".to_vec()),
            ],
            vec![discovery_response(&changed)],
        ]);
        let settings = Settings::new(api.base.clone());
        let http = api.http();
        let mut context = Context::new(api.base.clone(), pin());
        let ticket = open_ticket(&http, &settings, &mut context).await;
        let mut credentials = ApiCredentials::default();
        {
            let mut connection = http
                .credential_connection(settings.clone(), &mut context)
                .unwrap();
            assert!(matches!(
                connection.verify(ClientVersion::default(), &[]).await,
                Err(Error::Rejected(diagnostic)) if diagnostic.reason == Reason::instance_mismatch
            ));
            assert!(matches!(
                connection
                    .rpc(Method::RefreshTicket, Codec::Json, &mut credentials, |_| {
                        panic!("credential released")
                    })
                    .await,
                Err(Error::Rejected(diagnostic)) if diagnostic.reason == Reason::instance_mismatch
            ));
        }
        let renewals = Arc::new(AtomicUsize::new(0));
        assert_eq!(context.pin(), &pin());
        let renewal = Renewal {
            http: http.clone(),
            settings: settings.clone(),
            calls: renewals.clone(),
            action: OnRenew::Unexpected,
        };
        assert!(matches!(
            HttpSource::new(http, settings, context, ticket, renewal),
            Err(SourceError::Permanent(PermanentReason::InstanceMismatch))
        ));
        assert_eq!(renewals.load(Ordering::SeqCst), 0);
        assert!(credentials.reads.is_empty());
        assert_eq!(credentials.deletes, 0);
        depot.assert_connections(0);
        api.assert_connections(2);
        let logs = api.finish_async().await;
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].len(), 2);
        assert_eq!(logs[1].len(), 1);
        assert_discovery(&logs[1][0]);
        depot.finish_async().await;
    });
}

#[test]
fn unavailable_platform_trust_prevents_http_source_startup() {
    run(async {
        let api = Server::new(vec![]);
        let depot = Server::new(vec![]);
        let startup = async {
            let tls = Tls::new(
                Platform::WindowsNative,
                vec![api.cert.clone(), depot.cert.clone()],
            )?;
            let http = Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap();
            let (source, _) = source_for(&api, http, OnRenew::Unexpected).await;
            source
                .set_allowed_origins(vec![depot.base.origin()])
                .await
                .unwrap();
            let _ = source.fetch(request(), &CancellationToken::new()).await;
            Ok::<(), trust::Error>(())
        };
        assert!(matches!(
            startup.await,
            Err(trust::Error::Platform(diagnostic))
                if diagnostic.reason == Reason::platform_trust_unavailable
        ));
        api.assert_connections(0);
        depot.assert_connections(0);
        api.finish_async().await;
        depot.finish_async().await;
    });
}
