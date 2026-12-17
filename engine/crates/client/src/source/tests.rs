// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{future, net::Ipv4Addr, task::Poll};

use impluvium_protocol::{
    hash::Algorithm,
    keys::{Content, DepotTicket, KeyInput, SigningKey, TicketStatus},
    proto::impluvium::signed::v1::KeyRole,
    ticket::{self, AcceptanceSet, Issue, Time},
};
use impluvium_testkit::depot::{self, Fault, Rule, Trigger};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

use super::*;
use crate::{
    error::local,
    http::Http2ShutdownPause,
    transport::BaseUrl,
    trust::{Platform, Tls},
};

const VERSION: &str = "00000000-0000-4000-8000-000000000001";
const SUBJECT: &str = "00000000-0000-4000-8000-000000000002";
const MANIFEST: [u8; 32] = [7; 32];
const CHUNK: &[u8] = b"chunk with a partial body";
const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct ReadyPause {
    pub(super) entered: Notify,
    pub(super) resume: Notify,
}

enum Renewal {
    Unexpected,
    StopTrust {
        latched: Arc<Notify>,
        finish: Arc<Notify>,
    },
    Hang(Arc<Notify>),
}

impl TicketRenewal for Renewal {
    async fn renew(
        &self,
        context: &mut Context,
        _: &CancellationToken,
    ) -> Result<Ticket, SourceError> {
        match self {
            Self::Unexpected => panic!("unexpected renewal"),
            Self::StopTrust { latched, finish } => {
                let _ = context.rejected("renewal", local(Reason::instance_mismatch));
                latched.notify_one();
                finish.notified().await;
                Err(SourceError::TicketRenewalNeeded)
            }
            Self::Hang(started) => {
                started.notify_one();
                future::pending().await
            }
        }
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

async fn fixture(fault: Option<Fault>, renewal: Renewal) -> (depot::Server, HttpSource<Renewal>) {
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
    let now = Time {
        seconds: 1000,
        nanos: 0,
    };
    let bytes = ticket::issue(
        Issue {
            audience: VERSION,
            subject: SUBJECT,
            user_id: SUBJECT,
            manifest_ids: &[MANIFEST],
            now,
            lifetime_seconds: ticket::MIN_ISSUED_TTL_SECONDS,
        },
        &keys,
        &key,
    )
    .unwrap();
    let depot = depot::Server::start(depot::Config {
        audience: VERSION.into(),
        keys,
        now,
        path_prefix: String::new(),
        manifests: [(
            MANIFEST,
            [(request().chunk_id, Bytes::from_static(CHUNK))].into(),
        )]
        .into(),
        faults: fault
            .into_iter()
            .map(|fault| Rule {
                trigger: Trigger::Request(1),
                fault,
            })
            .collect(),
    })
    .await
    .unwrap();
    let source = source_for_depot(&depot.base_url(), bytes, http(), renewal);
    (depot, source)
}

fn http() -> Http {
    let tls = Tls::new(Platform::Linux, vec![]).unwrap();
    Http::new(&tls, "impluvium-test/0.1.0", DEADLINE).unwrap()
}

fn source_for_depot(
    endpoint: &str,
    bytes: Vec<u8>,
    http: Http,
    renewal: Renewal,
) -> HttpSource<Renewal> {
    use impluvium_protocol::api::trust::Pin;

    let base = BaseUrl::parse(endpoint).unwrap();
    let content = SigningKey::<Content>::from_seed(&[2; 32]);
    let pin = Pin::from_stored(VERSION.into(), content.public_key()).unwrap();
    let context = Context::new(base.clone(), pin);
    let ticket = context.test_download_ticket(bytes, VERSION.into(), MANIFEST, endpoint.into());
    HttpSource::new(http, Settings::new(base), context, ticket, renewal).unwrap()
}

#[tokio::test]
async fn origin_removal_while_waiting_for_sender_prevents_dispatch() {
    let (depot, mut source) = fixture(None, Renewal::Unexpected).await;
    let pause = Arc::new(ReadyPause::default());
    source.ready_pause = Some(pause.clone());
    let cancel = CancellationToken::new();
    let (fetch, ()) = timeout(DEADLINE, async {
        tokio::join!(source.fetch(request(), &cancel), async {
            pause.entered.notified().await;
            source.set_allowed_origins(vec![]).await.unwrap();
            pause.resume.notify_one();
        })
    })
    .await
    .unwrap();
    assert_eq!(
        fetch,
        Err(SourceError::Permanent(PermanentReason::InvalidRequest))
    );
    assert!(depot.requests().is_empty());
}

#[tokio::test]
async fn origin_removal_waits_for_cancelled_http2_socket() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let pause = Arc::new(Http2ShutdownPause::default());
    let mut http = http().http2_prior_knowledge();
    http.http2_shutdown_pause = Some(pause.clone());
    let source = source_for_depot(&endpoint, b"ticket".to_vec(), http, Renewal::Unexpected);
    let cancel = CancellationToken::new();

    let (fetch, ()) = timeout(DEADLINE, async {
        tokio::join!(source.fetch(request(), &cancel), async {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut preface = [0; 24];
            peer.read_exact(&mut preface).await.unwrap();
            assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
            let settings = [0, 0, 0, 4, 0, 0, 0, 0, 0];
            peer.write_all(&settings).await.unwrap();

            // Stop reading before dispatch. Cleanup is paused after the
            // outer driver exits, before the HTTP/2 writer is joined.
            pause.dispatched.notified().await;
            cancel.cancel();
            pause.closing.notified().await;
            let mut removal = std::pin::pin!(source.set_allowed_origins(vec![]));
            future::poll_fn(|cx| {
                assert!(removal.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            pause.resume.notify_one();
            removal.await.unwrap();
            assert!(pause.closed.load(Ordering::Acquire));

            // Drain any bytes already queued by TCP and require a closed
            // connection, even though the peer never sent a response.
            let mut buffered = Vec::new();
            if let Err(error) = peer.read_to_end(&mut buffered).await {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
            }
        })
    })
    .await
    .unwrap();
    assert_eq!(fetch, Err(SourceError::Cancelled));
    assert_eq!(
        source.fetch(request(), &CancellationToken::new()).await,
        Err(SourceError::Permanent(PermanentReason::InvalidRequest))
    );
}

#[tokio::test]
async fn renewal_trust_stop_while_waiting_for_sender_prevents_dispatch() {
    let latched = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let (depot, mut source) = fixture(
        None,
        Renewal::StopTrust {
            latched: latched.clone(),
            finish: finish.clone(),
        },
    )
    .await;
    let pause = Arc::new(ReadyPause::default());
    source.ready_pause = Some(pause.clone());
    let ticket = source.session.read().await.ticket.clone();
    let cancel = CancellationToken::new();
    let stopped = SourceError::Permanent(PermanentReason::InstanceMismatch);
    let (fetch, renewal, ()) = timeout(DEADLINE, async {
        tokio::join!(
            async {
                let result = source.fetch(request(), &cancel).await;
                finish.notify_one();
                result
            },
            async {
                pause.entered.notified().await;
                source.renew_ticket(&ticket, &cancel).await
            },
            async {
                latched.notified().await;
                pause.resume.notify_one();
            }
        )
    })
    .await
    .unwrap();
    assert_eq!(fetch, Err(stopped));
    assert_eq!(renewal, Err(stopped));
    assert!(depot.requests().is_empty());
}

#[tokio::test]
async fn hanging_renewal_does_not_hold_session_admission() {
    use impluvium_testkit::depot::StatusFault;

    let started = Arc::new(Notify::new());
    let (depot, source) = fixture(
        Some(Fault::Status(StatusFault::Unauthorized)),
        Renewal::Hang(started.clone()),
    )
    .await;
    let source = source.with_timeouts(Timeouts {
        renewal: Duration::from_millis(100),
        ..Timeouts::default()
    });
    let cancel = CancellationToken::new();
    let (first, second) = timeout(DEADLINE, async {
        tokio::join!(source.fetch(request(), &cancel), async {
            started.notified().await;
            // The update does not need the callback's cooperation.
            source.set_allowed_origins(vec![]).await.unwrap();
            assert!(source.session.read().await.active_renewal().is_some());
            source.fetch(request(), &cancel).await
        })
    })
    .await
    .unwrap();
    let expired = Err(retry(RetryReason::RenewalTimeout, None));
    assert_eq!(first, expired);
    assert_eq!(second, expired);
    assert_eq!(depot.requests().len(), 1);
    source
        .set_allowed_origins(vec![BaseUrl::parse(&depot.base_url()).unwrap().origin()])
        .await
        .unwrap();
    assert_eq!(source.fetch(request(), &cancel).await.unwrap(), CHUNK);
}

#[tokio::test]
async fn state_lock_admission_has_a_deadline() {
    let (depot, source) = fixture(None, Renewal::Unexpected).await;
    let source = source.with_timeouts(Timeouts {
        admission: Duration::from_millis(25),
        ..Timeouts::default()
    });
    let guard = source.session.write().await;
    let cancel = CancellationToken::new();
    let (fetch, update) = timeout(DEADLINE, async {
        tokio::join!(
            source.fetch(request(), &cancel),
            source.set_allowed_origins(vec![])
        )
    })
    .await
    .unwrap();
    assert_eq!(fetch, Err(retry(RetryReason::AdmissionTimeout, None)));
    assert_eq!(update, Err(retry(RetryReason::AdmissionTimeout, None)));
    drop(guard);
    assert!(depot.requests().is_empty());
}

#[tokio::test]
async fn cancellation_ends_body_read_after_chunk_prefix() {
    let (depot, mut source) = fixture(Some(Fault::StallAfterPrefix), Renewal::Unexpected).await;
    let progress = Arc::new(Notify::new());
    source.body_progress = Some(progress.clone());
    let cancel = CancellationToken::new();
    let (fetch, ()) = timeout(DEADLINE, async {
        tokio::join!(source.fetch(request(), &cancel), async {
            progress.notified().await;
            cancel.cancel();
        })
    })
    .await
    .unwrap();
    assert_eq!(fetch, Err(SourceError::Cancelled));
    assert_eq!(depot.requests().len(), 1);
    depot.release_stalls();
    assert_eq!(
        source
            .fetch(request(), &CancellationToken::new())
            .await
            .unwrap(),
        CHUNK
    );
}
