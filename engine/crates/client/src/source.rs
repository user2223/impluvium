// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Ticket-bound chunk acquisition on the shared Hyper transport.

use std::{
    error::Error as StdError,
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use impluvium_engine::{
    operation::CancellationToken,
    source::{ChunkRequest, Fetch, PermanentReason, RetryReason, Source, SourceError},
};
use impluvium_protocol::{
    api::errors::ErrorBody,
    proto::impluvium::v2::{DepotEndpoint, ErrorReason},
};
use tokio::{
    sync::{OwnedRwLockReadGuard, RwLock, RwLockWriteGuard, watch},
    time::{Instant, timeout, timeout_at},
};

use crate::{
    credentials::{Context, Ticket},
    error::{Code, Reason, broken_body, retry_after_header},
    http::{Http, Physical},
    release::{build_request, depot_token, read_response},
    response::{Binding, Chunk, Outcome},
    rpc::{self, Error, Settings},
    transport::{self, DepotTargets, Origin, Policy, PreparedRequest},
};

#[cfg(all(test, target_os = "linux"))]
mod tests;

#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// DNS, TCP, TLS and connection setup.
    pub connect: Duration,
    /// From waiting for sender readiness through the final response head.
    pub header: Duration,
    /// Maximum time without payload bytes while reading a body.
    pub idle: Duration,
    /// Maximum time to acquire shared source state.
    pub admission: Duration,
    /// Maximum time to run or wait for a ticket renewal.
    pub renewal: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            header: Duration::from_secs(30),
            idle: Duration::from_secs(30),
            admission: Duration::from_secs(30),
            renewal: Duration::from_secs(30),
        }
    }
}

/// Caller-owned renewal on the API side. Return a ticket obtained from a
/// verified RefreshTicket reply for the original version on this context. If
/// the API requires a new session that the callback cannot restore, return
/// `CredentialRenewalNeeded`. Opening another download requires a new source.
pub trait TicketRenewal: Send + Sync {
    fn renew(
        &self,
        context: &mut Context,
        cancel: &CancellationToken,
    ) -> impl Future<Output = Result<Ticket, SourceError>> + Send;
}

pub struct HttpSource<R> {
    http: Http,
    settings: Settings,
    timeouts: Timeouts,
    version: String,
    manifest_ids: Vec<Vec<u8>>,
    endpoints: Vec<DepotEndpoint>,
    session: Arc<RwLock<Session>>,
    library_changed: AtomicBool,
    renewal: R,
    #[cfg(all(test, target_os = "linux"))]
    ready_pause: Option<Arc<tests::ReadyPause>>,
    #[cfg(all(test, target_os = "linux"))]
    body_progress: Option<Arc<tokio::sync::Notify>>,
}

type RenewalResult = Option<Result<(), SourceError>>;

struct Session {
    context: Context,
    ticket: Arc<Ticket>,
    allowed_origins: Vec<Origin>,
    renewal: Option<watch::Receiver<RenewalResult>>,
}

impl Session {
    fn active_renewal(&self) -> Option<watch::Receiver<RenewalResult>> {
        self.renewal
            .as_ref()
            .filter(|result| result.has_changed().is_ok())
            .cloned()
    }
}

impl<R: TicketRenewal> HttpSource<R> {
    /// The initial ticket must come from this context's authenticated download
    /// response. Start with only the server origin allowed for depot requests.
    pub fn new(
        http: Http,
        settings: Settings,
        context: Context,
        mut ticket: Ticket,
        renewal: R,
    ) -> Result<Self, SourceError> {
        check_trust(&settings, &context)?;
        if settings.base.serialized() != context.base().serialized()
            || !context.owns_ticket(&ticket)
        {
            return Err(SourceError::Permanent(PermanentReason::InvalidRequest));
        }
        let version = ticket
            .verified_version
            .clone()
            .ok_or(SourceError::Permanent(PermanentReason::InvalidRequest))?;
        let endpoints = ticket
            .endpoints
            .take()
            .ok_or(SourceError::Permanent(PermanentReason::InvalidRequest))?;
        let allowed_origins = vec![settings.base.origin()];
        Ok(Self {
            http,
            settings,
            timeouts: Timeouts::default(),
            version,
            manifest_ids: ticket.manifest_ids.clone(),
            endpoints,
            session: Arc::new(RwLock::new(Session {
                context,
                ticket: Arc::new(ticket),
                allowed_origins,
                renewal: None,
            })),
            library_changed: AtomicBool::new(false),
            renewal,
            #[cfg(all(test, target_os = "linux"))]
            ready_pause: None,
            #[cfg(all(test, target_os = "linux"))]
            body_progress: None,
        })
    }

    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Replace the local origin allowlist. Each new request checks it, including
    /// redirect hops and the retry after renewal. The update takes effect when
    /// this method returns success.
    pub async fn set_allowed_origins(&self, origins: Vec<Origin>) -> Result<(), SourceError> {
        self.write_session().await?.allowed_origins = origins;
        Ok(())
    }

    async fn write_session(&self) -> Result<RwLockWriteGuard<'_, Session>, SourceError> {
        timeout(self.timeouts.admission, self.session.write())
            .await
            .map_err(|_| retry(RetryReason::AdmissionTimeout, None))
    }

    fn check_library(&self) -> Result<(), SourceError> {
        if self.library_changed.load(Ordering::Acquire) {
            return Err(SourceError::LibraryChanged);
        }
        Ok(())
    }

    fn check_session(&self, session: &Session) -> Result<(), SourceError> {
        self.check_library()?;
        check_trust(&self.settings, &session.context)
    }

    async fn ready_session(&self) -> Result<OwnedRwLockReadGuard<Session>, SourceError> {
        let deadline = Instant::now() + self.timeouts.renewal;
        loop {
            let session = timeout(self.timeouts.admission, self.session.clone().read_owned())
                .await
                .map_err(|_| retry(RetryReason::AdmissionTimeout, None))?;
            self.check_session(&session)?;
            let Some(renewal) = session.active_renewal() else {
                return Ok(session);
            };
            drop(session);
            wait_for_renewal(renewal, deadline).await?;
        }
    }

    async fn renew_ticket(
        &self,
        rejected: &Arc<Ticket>,
        cancel: &CancellationToken,
    ) -> Result<(), SourceError> {
        let deadline = Instant::now() + self.timeouts.renewal;
        let (mut context, result) = loop {
            let mut session = self.write_session().await?;
            self.check_session(&session)?;
            if !Arc::ptr_eq(&session.ticket, rejected) {
                return Ok(());
            }
            if let Some(renewal) = session.active_renewal() {
                drop(session);
                if wait_for_renewal(renewal, deadline).await? {
                    return Ok(());
                }
                continue;
            }
            let (result, receiver) = watch::channel(None);
            session.renewal = Some(receiver);
            break (session.context.for_renewal(), result);
        };
        // Registering the flight waits for previously started dials and
        // dispatches. New dials and dispatches wait for the flight to retire.
        // Dropping the owner closes the channel even when it is cancelled.
        let renewed = self.run_renewal(&mut context, rejected, cancel).await;
        if matches!(&renewed, Err(SourceError::LibraryChanged)) {
            self.library_changed.store(true, Ordering::Release);
        }
        let outcome = match renewed {
            Ok(ticket) => match self.write_session().await {
                Ok(mut session) => self.check_session(&session).map(|()| {
                    session.ticket = Arc::new(ticket);
                }),
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let _ = result.send_replace(Some(outcome));
        outcome
    }

    async fn run_renewal(
        &self,
        context: &mut Context,
        rejected: &Ticket,
        cancel: &CancellationToken,
    ) -> Result<Ticket, SourceError> {
        let renewed = timeout(self.timeouts.renewal, self.renewal.renew(context, cancel)).await;
        check_trust(&self.settings, context)?;
        let ticket = renewed.map_err(|_| retry(RetryReason::RenewalTimeout, None))??;
        if !context.owns_ticket(rejected) || !context.owns_ticket(&ticket) {
            return Err(SourceError::Permanent(PermanentReason::InvalidRequest));
        }
        if ticket.endpoints.is_some() {
            return Err(SourceError::ReopenDownload);
        }
        if ticket.verified_version.as_deref() != Some(self.version.as_str()) {
            return Err(SourceError::Permanent(PermanentReason::InvalidRequest));
        }
        if ticket.manifest_ids != self.manifest_ids {
            return Err(SourceError::LibraryChanged);
        }
        Ok(ticket)
    }

    async fn fetch_chunk(
        &self,
        request: ChunkRequest,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, SourceError> {
        self.check_library()?;
        let binding = Binding::chunk(Chunk {
            size: request.length,
            id: request.chunk_id,
            algorithm: request.algorithm,
            range: None,
        })
        .ok_or(SourceError::Permanent(PermanentReason::InvalidRequest))?;
        if !self
            .manifest_ids
            .iter()
            .any(|id| id.as_slice() == request.manifest_id)
        {
            return Err(SourceError::Permanent(PermanentReason::InvalidRequest));
        }
        match self.attempt(request, &binding).await? {
            Attempt::Chunk(bytes) => Ok(bytes),
            Attempt::Unauthorized(rejected) => {
                self.renew_ticket(&rejected, cancel).await?;
                match self.attempt(request, &binding).await? {
                    Attempt::Chunk(bytes) => Ok(bytes),
                    Attempt::Unauthorized(_) => Err(SourceError::TicketRenewalNeeded),
                }
            }
        }
    }

    fn targets(&self, session: &Session, request: ChunkRequest) -> DepotTargets {
        DepotTargets::for_endpoints(
            &self.endpoints,
            &session.allowed_origins,
            &request.manifest_id,
            &request.chunk_id,
        )
    }

    fn policy<'a>(&'a self, depots: &'a DepotTargets) -> Policy<'a> {
        let mut policy = self.settings.policy(true);
        policy.depots = depots;
        policy
    }

    fn check_destination(
        &self,
        session: &Session,
        request: ChunkRequest,
        prepared: &PreparedRequest,
    ) -> Result<(), SourceError> {
        let targets = self.targets(session, request);
        transport::preflight(
            &self.policy(&targets),
            prepared.url().as_str(),
            prepared.binding().clone(),
        )
        .map(|_| ())
        .map_err(|error| map_error(&Error::from(error), false))
    }

    async fn wait_for_sender(&self, physical: &mut Physical) -> Result<(), SourceError> {
        physical
            .ready()
            .await
            .map_err(|error| map_error(&error, false))?;
        #[cfg(all(test, target_os = "linux"))]
        if let Some(pause) = &self.ready_pause {
            pause.entered.notify_one();
            pause.resume.notified().await;
        }
        Ok(())
    }

    async fn attempt(
        &self,
        request: ChunkRequest,
        binding: &Binding,
    ) -> Result<Attempt, SourceError> {
        let original = {
            let session = self.ready_session().await?;
            let targets = self.targets(&session, request);
            let url = targets
                .urls()
                .first()
                .ok_or(SourceError::Permanent(PermanentReason::InvalidRequest))?;
            transport::preflight(&self.policy(&targets), url.as_str(), binding.clone())
                .map_err(|error| map_error(&Error::from(error), false))?
        };
        let mut prepared = original.clone();
        let mut followed = 0;
        loop {
            let uri = prepared
                .url()
                .as_str()
                .parse()
                .map_err(|_| SourceError::Permanent(PermanentReason::InvalidRequest))?;
            let mut physical = {
                let session = self.ready_session().await?;
                self.check_destination(&session, request, &prepared)?;
                timeout(self.timeouts.connect, self.http.open_physical(uri))
                    .await
                    .map_err(|_| retry(RetryReason::ConnectTimeout, None))?
                    .map_err(|error| map_error(&error, false))?
            };
            let header_deadline = Instant::now() + self.timeouts.header;
            let dispatch = async {
                self.wait_for_sender(&mut physical).await?;
                let session = self.ready_session().await?;
                self.check_destination(&session, request, &prepared)?;
                if Instant::now() >= header_deadline {
                    return Err(retry(RetryReason::HeaderTimeout, None));
                }
                let token = depot_token(&session.context, &prepared, &session.ticket)
                    .map_err(|error| map_error(&error, false))?;
                let outgoing = build_request(&prepared, Bytes::new(), Some(token))
                    .map_err(|error| map_error(&error, false))?;
                let ticket = session.ticket.clone();
                let incoming = physical
                    .send_guarded(&self.http, outgoing, session)
                    .await
                    .map_err(|error| map_error(&error, false))?;
                Ok((incoming, ticket))
            };
            let (incoming, ticket) = timeout_at(header_deadline, dispatch)
                .await
                .map_err(|_| retry(RetryReason::HeaderTimeout, None))??;
            let status = incoming.status().as_u16();
            let delay = retry_after_header(incoming.headers());
            let response = read_response(&prepared, incoming, Some(self.timeouts.idle), || {
                #[cfg(all(test, target_os = "linux"))]
                if let Some(progress) = &self.body_progress {
                    progress.notify_one();
                }
            })
            .await;
            // End this dispatch before obtaining a permit for a redirect or
            // letting the caller start renewal.
            drop(physical);
            match response {
                Ok(Outcome::Success(body)) => {
                    if body.bytes().len() as u64 != request.length {
                        return Err(retry(RetryReason::LengthMismatch, None));
                    }
                    return Ok(Attempt::Chunk(body.into_bytes()));
                }
                Ok(Outcome::Redirect(location)) => {
                    let session = self.ready_session().await?;
                    let targets = self.targets(&session, request);
                    prepared = transport::redirect_from_head(
                        &self.policy(&targets),
                        &original,
                        prepared.url(),
                        followed,
                        location.as_deref(),
                    )
                    .map_err(|_| SourceError::Permanent(PermanentReason::RedirectDenied))?;
                    followed += 1;
                }
                Ok(Outcome::Error(body)) => {
                    if body.code() == Code::unauthenticated {
                        return Ok(Attempt::Unauthorized(ticket));
                    }
                    let error = checked_error(&body, delay);
                    if error == SourceError::LibraryChanged {
                        self.library_changed.store(true, Ordering::Release);
                    }
                    return Err(error);
                }
                Ok(Outcome::Events) => {
                    return Err(SourceError::Permanent(PermanentReason::InvalidResponse));
                }
                Err(error) if status != 200 && is_broken_body(&error) => {
                    return Err(status_fallback(status, delay));
                }
                Err(error) => return Err(map_error(&error, status == 200)),
            }
        }
    }
}

impl<R: TicketRenewal> Source for HttpSource<R> {
    fn fetch<'a>(&'a self, request: ChunkRequest, cancel: &'a CancellationToken) -> Fetch<'a> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(SourceError::Cancelled),
                result = self.fetch_chunk(request, cancel) => result,
            }
        })
    }
}

enum Attempt {
    Chunk(Vec<u8>),
    Unauthorized(Arc<Ticket>),
}

async fn wait_for_renewal(
    mut renewal: watch::Receiver<RenewalResult>,
    deadline: Instant,
) -> Result<bool, SourceError> {
    if Instant::now() >= deadline {
        return Err(retry(RetryReason::RenewalTimeout, None));
    }
    let result = timeout_at(deadline, renewal.wait_for(Option::is_some))
        .await
        .map_err(|_| retry(RetryReason::RenewalTimeout, None))?;
    // A canceled owner closes the channel without publishing a result.
    match result {
        Ok(result) => (*result).transpose().map(|value| value.is_some()),
        Err(_) => Ok(false),
    }
}

fn check_trust(settings: &Settings, context: &Context) -> Result<(), SourceError> {
    if let Some(diagnostic) = context.stopped().or(settings.trust.diagnostic()) {
        return Err(SourceError::Permanent(trust_reason(diagnostic.reason)));
    }
    Ok(())
}

fn trust_reason(reason: Reason) -> PermanentReason {
    match reason {
        Reason::platform_trust_unavailable => PermanentReason::TrustUnavailable,
        Reason::instance_mismatch => PermanentReason::InstanceMismatch,
        Reason::content_key_changed => PermanentReason::ContentKeyChanged,
        _ => PermanentReason::TrustRejected,
    }
}

fn retry(reason: RetryReason, seconds: Option<u32>) -> SourceError {
    SourceError::Retryable {
        reason,
        delay: seconds.map(|seconds| Duration::from_secs(u64::from(seconds))),
    }
}

fn checked_error(body: &ErrorBody, delay: Option<u32>) -> SourceError {
    let wire = body.wire();
    match (wire.code, wire.reason) {
        (Code::permission_denied, Some(ErrorReason::TicketScope)) => SourceError::ReopenDownload,
        (Code::permission_denied, _) => SourceError::Permanent(PermanentReason::AccessDenied),
        (Code::not_found, _) => SourceError::NotFound,
        (Code::aborted, Some(ErrorReason::LibraryChanged)) => SourceError::LibraryChanged,
        (Code::resource_exhausted | Code::unavailable, Some(ErrorReason::RateLimited)) => {
            let delay = delay.or_else(|| {
                body.info()
                    .map(|info| info.retry_after_seconds)
                    .filter(|seconds| *seconds != 0)
            });
            retry(RetryReason::RateLimited, delay)
        }
        (Code::unavailable, Some(ErrorReason::ServerStarting)) => {
            retry(RetryReason::ServerStarting, delay)
        }
        (
            Code::unavailable
            | Code::deadline_exceeded
            | Code::internal
            | Code::resource_exhausted
            | Code::data_loss
            | Code::unknown,
            _,
        ) => retry(RetryReason::Unavailable, delay),
        (Code::invalid_argument | Code::out_of_range, _) => {
            SourceError::Permanent(PermanentReason::InvalidRequest)
        }
        _ => SourceError::Permanent(PermanentReason::InvalidResponse),
    }
}

fn status_fallback(status: u16, delay: Option<u32>) -> SourceError {
    match broken_body(status).reason {
        Reason::rate_limited => retry(RetryReason::RateLimited, delay),
        Reason::server_unavailable => retry(RetryReason::Unavailable, delay),
        Reason::request_too_large => SourceError::Permanent(PermanentReason::InvalidRequest),
        _ => retry(RetryReason::InvalidResponse, delay),
    }
}

fn is_broken_body(error: &Error) -> bool {
    rpc::diagnostic(error).is_some_and(|diagnostic| {
        matches!(
            diagnostic.reason,
            Reason::broken_error_body
                | Reason::request_too_large
                | Reason::rate_limited
                | Reason::server_unavailable
        )
    })
}

fn map_error(error: &Error, chunk_body: bool) -> SourceError {
    match error {
        Error::Transport(cause) => transport_error(cause.as_ref(), chunk_body),
        Error::Rejected(diagnostic) => match diagnostic.reason {
            Reason::response_too_large => retry(RetryReason::LengthMismatch, None),
            Reason::platform_trust_unavailable
            | Reason::instance_mismatch
            | Reason::content_key_changed => {
                SourceError::Permanent(trust_reason(diagnostic.reason))
            }
            Reason::origin_not_allowed | Reason::insecure_scheme_not_allowed => {
                SourceError::Permanent(PermanentReason::InvalidRequest)
            }
            _ => SourceError::Permanent(PermanentReason::InvalidResponse),
        },
        Error::CredentialsRequireVerifiedConnection | Error::CredentialPurposeMismatch => {
            SourceError::Permanent(PermanentReason::InvalidRequest)
        }
        _ => SourceError::Permanent(PermanentReason::InvalidResponse),
    }
}

fn transport_error(error: &(dyn StdError + 'static), chunk_body: bool) -> SourceError {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if error.is::<tokio::time::error::Elapsed>() {
            return retry(RetryReason::IdleTimeout, None);
        }
        if error.downcast_ref::<rustls::Error>().is_some_and(|tls| {
            matches!(
                tls,
                rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented
            )
        }) {
            return SourceError::Permanent(PermanentReason::TrustRejected);
        }
        if chunk_body
            && error
                .downcast_ref::<hyper::Error>()
                .is_some_and(hyper::Error::is_incomplete_message)
        {
            return retry(RetryReason::LengthMismatch, None);
        }
        if let Some(io) = error.downcast_ref::<io::Error>() {
            if chunk_body && io.kind() == io::ErrorKind::UnexpectedEof {
                return retry(RetryReason::LengthMismatch, None);
            }
            cause = io.get_ref().map(|inner| inner as &(dyn StdError + 'static));
        } else {
            cause = error.source();
        }
    }
    retry(RetryReason::Connection, None)
}
