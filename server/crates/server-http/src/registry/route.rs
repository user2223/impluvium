// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! One route declaration: method, path, policy and contract.

use std::time::Duration;

use axum::body::{Body, HttpBody};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::handler::Handler;
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{self, MethodFilter, MethodRouter};
use server_api_types::export::ShapeRoot;
use server_api_types::{ErrorCode, TS};
use server_domain::policy::Policy;

use super::{PathTemplate, RegistryError};
use crate::error::error_response;
use crate::router::{GateState, enforce_policy};

/// HTTP methods a route may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Method {
    /// `GET`; read contracts also answer `HEAD`.
    Get,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl Method {
    /// Upper-case method name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub(crate) fn filter(self) -> MethodFilter {
        match self {
            Self::Get => MethodFilter::GET,
            Self::Post => MethodFilter::POST,
            Self::Put => MethodFilter::PUT,
            Self::Patch => MethodFilter::PATCH,
            Self::Delete => MethodFilter::DELETE,
        }
    }

    /// Whether the method never changes state.
    pub fn is_safe(self) -> bool {
        self == Self::Get
    }
}

/// Type of a path or query parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    /// Arbitrary text.
    String,
    /// Unsigned 32-bit integer, represented as an exact JavaScript number.
    Integer,
    /// UUID in hyphenated form.
    Uuid,
    /// `true` or `false`.
    Boolean,
    /// Repeated query values, preserving array semantics.
    StringArray,
}

impl ParamType {
    /// Stable name for inventories.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Uuid => "uuid",
            Self::Boolean => "boolean",
            Self::StringArray => "string-array",
        }
    }
}

/// A named, typed parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamSpec {
    /// Parameter name; for path parameters the name used in the template.
    pub name: &'static str,
    /// Declared type.
    pub kind: ParamType,
    /// Wire encoding for query fields; unused for path parameters.
    pub codec: QueryCodec,
}

/// Kind of request body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// No body.
    None,
    /// A JSON document.
    Json,
    /// An `application/x-www-form-urlencoded` form.
    Form,
    /// Raw bytes, bounded before the handler runs, including for streamed requests.
    Binary,
    /// A bounded multipart form, buffered but not parsed by the registry.
    Multipart,
}

impl BodyKind {
    /// Stable name for inventories.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Json => "json",
            Self::Form => "form",
            Self::Binary => "binary",
            Self::Multipart => "multipart",
        }
    }
}

/// Kind of successful response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseKind {
    /// A JSON document.
    Json,
    /// A plain-text body.
    Text,
    /// No body.
    Empty,
    /// A redirect.
    Redirect,
    /// A streamed body.
    Stream,
    /// Raw binary on 200, no body on conditional 304 or HEAD.
    BinaryOrEmpty,
    /// A JSON document on 200, or no body on 204.
    JsonOrEmpty,
}

impl ResponseKind {
    /// Stable name for inventories.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Empty => "empty",
            Self::Redirect => "redirect",
            Self::Stream => "stream",
            Self::BinaryOrEmpty => "binary-or-empty",
            Self::JsonOrEmpty => "json-or-empty",
        }
    }
}

/// Encoding of one declared query field. Query shapes retain optionality and values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryCodec {
    /// One percent-encoded value per key.
    Scalar,
    /// One occurrence per array element, including one key for a singleton.
    /// An empty array omits the key. On input, a single empty value also means
    /// an empty array; empty members of longer arrays and commas remain values.
    RepeatedKey,
    /// A single string containing comma-separated values.
    Csv,
}

impl QueryCodec {
    /// Stable wire codec name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::RepeatedKey => "repeated-key",
            Self::Csv => "csv",
        }
    }
}

/// One successful status and its wire representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// HTTP success status.
    pub status: u16,
    /// Representation of this status.
    pub kind: AnswerKind,
    /// DTO root, when this representation has a descriptor.
    pub shape: Option<ShapeRoot>,
}

/// A status-specific answer codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerKind {
    /// JSON, including JSON null.
    Json,
    /// Plain text.
    Text,
    /// No response body.
    Empty,
    /// Browser navigation with a Location header.
    Redirect,
    /// Raw bytes.
    Binary,
    /// Streaming bytes.
    Stream,
}

impl AnswerKind {
    /// Stable representation name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Empty => "empty",
            Self::Redirect => "redirect",
            Self::Binary => "binary",
            Self::Stream => "stream",
        }
    }
}

/// A response or request header descriptor; values never contain credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderSpec {
    /// Required redirect target.
    Location,
    /// Wire media type.
    ContentType,
    /// Object validator, including an empty validator.
    Etag,
    /// Conditional download validator.
    IfNoneMatch,
    /// Cache directive.
    CacheControl,
    /// Session mutation, with the shared cookie attributes.
    SetCookie,
    /// Browser proof of intent for device pairing over plain HTTP.
    PairingIntent,
}

impl HeaderSpec {
    /// HTTP header name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Location => "Location",
            Self::ContentType => "Content-Type",
            Self::Etag => "ETag",
            Self::IfNoneMatch => "If-None-Match",
            Self::CacheControl => "Cache-Control",
            Self::SetCookie => "Set-Cookie",
            Self::PairingIntent => "X-Impluvium-Pairing",
        }
    }
}

/// How cross-site request forgery is handled for the route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Csrf {
    /// Safe methods only; nothing to protect.
    NotApplicable,
    /// The request must pass the CSRF check.
    Required,
    /// A legacy state-changing GET requires same-origin evidence and rejects HEAD.
    SameOriginGet,
    /// A state-changing route that is deliberately exempt, with the reason.
    Exempt(&'static str),
}

impl Csrf {
    /// Stable name for inventories.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotApplicable => "not_applicable",
            Self::Required => "required",
            Self::SameOriginGet => "same_origin_get",
            Self::Exempt(_) => "exempt",
        }
    }
}

/// Size and time limits of a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest accepted request body in bytes.
    pub max_body_bytes: u64,
    /// Time limit for handling the request.
    pub timeout: Duration,
}

impl Limits {
    /// Creates the limits; they are validated when the route is built.
    pub fn new(max_body_bytes: u64, timeout: Duration) -> Self {
        Self {
            max_body_bytes,
            timeout,
        }
    }
}

/// The shared session-cookie wire descriptor; no credential value is retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionCookieSpec {
    /// Name on a secure external origin.
    pub secure_name: &'static str,
    /// Name on a plain HTTP external origin.
    pub plain_name: &'static str,
    /// Cookie path.
    pub path: &'static str,
    /// Prevent JavaScript access.
    pub http_only: bool,
    /// SameSite attribute.
    pub same_site: &'static str,
}

/// Everything a route promises besides its policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    path_params: Vec<ParamSpec>,
    query_params: Vec<ParamSpec>,
    raw_query: bool,
    request_body: BodyKind,
    response: ResponseKind,
    success_statuses: Vec<u16>,
    csrf: Csrf,
    limits: Limits,
    request_shape: Option<ShapeRoot>,
    query_shape: Option<ShapeRoot>,
    response_shape: Option<ShapeRoot>,
    shape_error: Option<String>,
    session_cookie: bool,
    no_store: bool,
    request_headers: Vec<HeaderSpec>,
    response_headers: Vec<HeaderSpec>,
}

impl Contract {
    /// Starts a contract from the parts every route needs: the kind of
    /// response, the permitted success statuses (200 to 399) and the limits.
    /// The CSRF mode defaults to [`Csrf::NotApplicable`], which is only valid
    /// for safe methods.
    pub fn new(response: ResponseKind, success_statuses: &[u16], limits: Limits) -> Self {
        Self {
            path_params: Vec::new(),
            query_params: Vec::new(),
            raw_query: false,
            request_body: BodyKind::None,
            response,
            success_statuses: success_statuses.to_vec(),
            csrf: Csrf::NotApplicable,
            limits,
            request_shape: None,
            query_shape: None,
            response_shape: None,
            shape_error: None,
            session_cookie: false,
            no_store: false,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
        }
    }

    /// Names the shape of the request body (a type of `server-api-types`, by its
    /// TypeScript name).
    pub fn request_shape<T: TS + 'static + ?Sized>(mut self) -> Self {
        self.request_shape = match ShapeRoot::of::<T>() {
            Ok(shape) => Some(shape),
            Err(error) => {
                self.shape_error = Some(error);
                None
            }
        };
        self
    }

    /// Names the shape of the query string.
    pub fn query_shape<T: TS + 'static + ?Sized>(mut self) -> Self {
        self.query_shape = match ShapeRoot::of::<T>() {
            Ok(shape) => Some(shape),
            Err(error) => {
                self.shape_error = Some(error);
                None
            }
        };
        self
    }

    /// Names the shape of a successful answer, including a raw binary body descriptor.
    pub fn response_shape<T: TS + 'static + ?Sized>(mut self) -> Self {
        self.response_shape = match ShapeRoot::of::<T>() {
            Ok(shape) => Some(shape),
            Err(error) => {
                self.shape_error = Some(error);
                None
            }
        };
        self
    }

    /// Declares that a successful answer carries a `Set-Cookie` header for the session
    /// cookie. The header contract is that of `auth::cookie`: the name is
    /// `session_cookie_name`, the attributes are `Path=/`, `HttpOnly`, `SameSite=Lax`, a
    /// `Max-Age`, and `Secure` over https. The value is never part of a contract.
    /// Such an answer is never cached, so this also implies [`Contract::no_store`].
    pub fn sets_session_cookie(mut self) -> Self {
        self.session_cookie = true;
        self.no_store = true;
        self
    }

    /// Declares that no answer of the route may be cached: the router sets
    /// `Cache-Control: no-store` on the response of the route and replaces any `Cache-Control`
    /// the handler set. Used where a successful answer carries a secret or the account of the
    /// caller. Routes under `/api/` get `no-store` without this unless their handler sets its own
    /// `Cache-Control`.
    pub fn no_store(mut self) -> Self {
        self.no_store = true;
        self
    }

    /// Declares a path parameter; every template parameter needs one.
    pub fn path_param(mut self, name: &'static str, kind: ParamType) -> Self {
        self.path_params.push(ParamSpec {
            name,
            kind,
            codec: QueryCodec::Scalar,
        });
        self
    }

    /// Retains the declared query type and codec for validation.
    pub(in crate::registry) fn query_field(mut self, field: ParamSpec) -> Self {
        self.query_params.push(field);
        self
    }

    pub(in crate::registry) fn raw_query(mut self) -> Self {
        self.raw_query = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn has_raw_query(&self) -> bool {
        self.raw_query
    }

    /// Declares a query parameter with its default wire codec.
    pub fn query_param(mut self, name: &'static str, kind: ParamType) -> Self {
        let codec = if kind == ParamType::StringArray {
            QueryCodec::RepeatedKey
        } else {
            QueryCodec::Scalar
        };
        self.query_params.push(ParamSpec { name, kind, codec });
        self
    }

    /// Declares a comma-separated string query field, preserving its wire DTO.
    pub fn csv_query_param(mut self, name: &'static str) -> Self {
        self.query_params.push(ParamSpec {
            name,
            kind: ParamType::String,
            codec: QueryCodec::Csv,
        });
        self
    }

    /// Query codec for a declared field.
    pub fn query_codec(param: &ParamSpec) -> QueryCodec {
        param.codec
    }

    /// Retained roots for recursive DTO export.
    pub fn shape_roots(&self) -> impl Iterator<Item = &ShapeRoot> {
        [
            self.request_shape.as_ref(),
            self.query_shape.as_ref(),
            self.response_shape.as_ref(),
        ]
        .into_iter()
        .flatten()
    }

    /// Status-specific answers. Conditional and no-content statuses never carry a body.
    pub fn answers(&self) -> Vec<Answer> {
        let mut answers: Vec<_> = self
            .success_statuses
            .iter()
            .map(|&status| {
                let kind = if status == 204 || status == 304 {
                    AnswerKind::Empty
                } else {
                    match self.response {
                        ResponseKind::Json | ResponseKind::JsonOrEmpty => AnswerKind::Json,
                        ResponseKind::Text => AnswerKind::Text,
                        ResponseKind::Empty => AnswerKind::Empty,
                        ResponseKind::Redirect => AnswerKind::Redirect,
                        ResponseKind::Stream => AnswerKind::Stream,
                        ResponseKind::BinaryOrEmpty => AnswerKind::Binary,
                    }
                };
                let shape = match kind {
                    AnswerKind::Json | AnswerKind::Binary | AnswerKind::Stream => {
                        self.response_shape.clone()
                    }
                    AnswerKind::Empty | AnswerKind::Redirect | AnswerKind::Text => None,
                };
                Answer {
                    status,
                    kind,
                    shape,
                }
            })
            .collect();
        answers.sort_by_key(|answer| answer.status);
        answers
    }

    /// Describes an admitted request header without changing extraction.
    pub fn request_header(mut self, header: HeaderSpec) -> Self {
        self.request_headers.push(header);
        self
    }

    /// Describes an answer header without changing the handler.
    pub fn response_header(mut self, header: HeaderSpec) -> Self {
        self.response_headers.push(header);
        self
    }

    /// Declared request headers, including headers consumed by the gate.
    pub fn request_headers(&self) -> Vec<HeaderSpec> {
        let mut headers = self.request_headers.clone();
        if self.csrf == Csrf::SameOriginGet {
            headers.push(HeaderSpec::PairingIntent);
        }
        headers
    }

    /// Declared answer headers, including codec, cookie and cache requirements.
    pub fn response_headers(&self) -> Vec<HeaderSpec> {
        let mut headers = self.response_headers.clone();
        if self.response == ResponseKind::Redirect {
            headers.push(HeaderSpec::Location);
        }
        if !matches!(self.response, ResponseKind::Empty | ResponseKind::Redirect) {
            headers.push(HeaderSpec::ContentType);
        }
        if self.session_cookie {
            headers.push(HeaderSpec::SetCookie);
        }
        if self.no_store {
            headers.push(HeaderSpec::CacheControl);
        }
        headers.sort_by_key(|header| header.as_str());
        headers.dedup();
        headers
    }

    /// Declares the kind of request body.
    pub fn request_body(mut self, kind: BodyKind) -> Self {
        self.request_body = kind;
        self
    }

    /// Sets the CSRF handling.
    pub fn csrf(mut self, csrf: Csrf) -> Self {
        self.csrf = csrf;
        self
    }

    /// Declared path parameters.
    pub fn path_params(&self) -> &[ParamSpec] {
        &self.path_params
    }

    /// Declared query parameters.
    pub fn query_params(&self) -> &[ParamSpec] {
        &self.query_params
    }

    /// Kind of request body.
    pub fn request_body_kind(&self) -> BodyKind {
        self.request_body
    }

    /// Kind of successful response.
    pub fn response(&self) -> ResponseKind {
        self.response
    }

    /// Permitted success statuses.
    pub fn success_statuses(&self) -> &[u16] {
        &self.success_statuses
    }

    /// CSRF handling.
    pub fn csrf_mode(&self) -> Csrf {
        self.csrf
    }

    /// Whether this contract uses the ordinary GET-to-HEAD behavior.
    pub(crate) fn allows_head(&self) -> bool {
        self.csrf != Csrf::SameOriginGet
    }

    /// Size and time limits.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The shape of the request body, if the contract names one.
    pub fn request_shape_name(&self) -> Option<&str> {
        self.request_shape.as_ref().map(ShapeRoot::name)
    }

    /// The shape of the query string, if the contract names one.
    pub fn query_shape_name(&self) -> Option<&str> {
        self.query_shape.as_ref().map(ShapeRoot::name)
    }

    /// The shape of the answer, if the contract names one.
    pub fn response_shape_name(&self) -> Option<&str> {
        self.response_shape.as_ref().map(ShapeRoot::name)
    }

    /// Whether every answer of the route carries `Cache-Control: no-store`.
    pub fn is_no_store(&self) -> bool {
        self.no_store
    }

    /// Session cookie attributes, with Secure selected by the configured external origin.
    /// Max-Age is expressed in seconds by the session-cookie builder.
    pub fn session_cookie(&self) -> Option<SessionCookieSpec> {
        self.session_cookie.then_some(SessionCookieSpec {
            secure_name: crate::auth::SECURE_COOKIE_NAME,
            plain_name: crate::auth::PLAIN_COOKIE_NAME,
            path: crate::auth::COOKIE_PATH,
            http_only: crate::auth::COOKIE_HTTP_ONLY,
            same_site: crate::auth::COOKIE_SAME_SITE,
        })
    }

    /// Whether a successful answer sets the session cookie.
    pub fn session_cookie_is_set(&self) -> bool {
        self.session_cookie
    }
}

/// A validated route ready for registration.
pub struct Route {
    pub(in crate::registry) method: Method,
    pub(in crate::registry) path: PathTemplate,
    pub(in crate::registry) policy: Policy,
    pub(in crate::registry) contract: Contract,
    pub(in crate::registry) endpoint: MethodRouter,
}

impl Route {
    /// Declares a route inside the adapter. Public callers use typed endpoints.
    /// The handler is wrapped so that the policy runs before it and every
    /// response carries the marker the router checks at run time.
    pub(in crate::registry) fn new<H, T>(
        method: Method,
        path: &str,
        policy: Policy,
        contract: Contract,
        handler: H,
    ) -> Result<Self, RegistryError>
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        let path = PathTemplate::parse(path).map_err(RegistryError::InvalidPath)?;
        validate(method, &path, &contract)?;
        // An exemption would leave a cookie-authenticated write without CSRF
        // protection, so only public routes may be exempt.
        if matches!(contract.csrf, Csrf::Exempt(_)) && policy.public_reason().is_none() {
            return Err(RegistryError::CsrfMismatch(path.as_str().to_owned()));
        }
        let mut base: MethodRouter = routing::on(method.filter(), handler);
        let limit = usize::try_from(contract.limits.max_body_bytes).unwrap_or(usize::MAX);
        // DefaultBodyLimit is extractor-based and cannot bound a handler reading Request's
        // body directly. Raw and multipart uploads are buffered inside the policy gate,
        // so CSRF and authorization run before body consumption, even without Content-Length.
        if matches!(
            contract.request_body,
            BodyKind::Binary | BodyKind::Multipart
        ) {
            base = base.layer(middleware::from_fn_with_state(
                (limit, contract.request_body),
                bound_upload_body,
            ));
        }
        let gate = middleware::from_fn_with_state(
            GateState::new(policy.clone(), contract.csrf),
            enforce_policy,
        );
        // The body limit is the outer layer: it must be in place before the
        // handler reads the body.
        let gated: MethodRouter = base.layer(gate);
        let limited: MethodRouter = gated.layer(DefaultBodyLimit::max(limit));
        // The outermost layer. It covers the 2xx and 3xx answers of the handler and the
        // preformatted errors it returns; the errors of the gate and of the renderer already
        // carry `no-store` from the error renderer. Answers under `/api/` get `no-store` unless
        // they set their own `Cache-Control`; a route that is marked `no_store` always gets it.
        let cache = CachePolicy {
            forced: contract.no_store,
            api: path.as_str().starts_with("/api/"),
        };
        let endpoint: MethodRouter =
            limited.layer(middleware::from_fn_with_state(cache, set_cache_control));
        Ok(Self {
            method,
            path,
            policy,
            contract,
            endpoint,
        })
    }

    /// Consumes the checked route for router assembly without exposing mutable metadata.
    pub(crate) fn into_parts(self) -> (Method, PathTemplate, MethodRouter, bool) {
        let head = self.method == Method::Get && self.contract.allows_head();
        (self.method, self.path, self.endpoint, head)
    }

    /// Raw fixtures exercise the router independently of the typed handler adapter.
    #[cfg(test)]
    pub(crate) fn raw_for_test<H, T>(
        method: Method,
        path: &str,
        policy: Policy,
        contract: Contract,
        handler: H,
    ) -> Result<Self, RegistryError>
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        Self::new(method, path, policy, contract, handler)
    }

    /// A route whose endpoint skips the policy gate, so router tests can prove that the
    /// marker check catches an endpoint assembled without it.
    #[cfg(test)]
    pub(crate) fn ungated_for_test(
        method: Method,
        path: PathTemplate,
        policy: Policy,
        contract: Contract,
        endpoint: MethodRouter,
    ) -> Self {
        Self {
            method,
            path,
            policy,
            contract,
            endpoint,
        }
    }
}

async fn bound_upload_body(
    State((limit, kind)): State<(usize, BodyKind)>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(length) = request.headers().get(header::CONTENT_LENGTH) {
        let Ok(length) = length.to_str() else {
            return error_response(ErrorCode::BadRequest);
        };
        if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
            return error_response(ErrorCode::BadRequest);
        }
        if length
            .parse::<u64>()
            .ok()
            .is_none_or(|length| length > u64::try_from(limit).unwrap_or(u64::MAX))
        {
            return error_response(ErrorCode::PayloadTooLarge);
        }
    }
    if kind == BodyKind::Multipart
        && !request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(valid_multipart_content_type)
    {
        return error_response(ErrorCode::BadRequest);
    }
    let (parts, body) = request.into_parts();
    let mut body = body;
    let mut bytes = Vec::new();
    while let Some(frame) =
        std::future::poll_fn(|context| std::pin::Pin::new(&mut body).poll_frame(context)).await
    {
        let Ok(frame) = frame else {
            return error_response(ErrorCode::BadRequest);
        };
        if let Ok(data) = frame.into_data() {
            if data.len() > limit.saturating_sub(bytes.len()) {
                return error_response(ErrorCode::PayloadTooLarge);
            }
            bytes.extend_from_slice(&data);
        }
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

/// Checks only the media type and boundary parameter; parsing parts belongs to the handler.
fn valid_multipart_content_type(value: &str) -> bool {
    let mut parts = value.split(';');
    if !parts
        .next()
        .is_some_and(|part| part.trim().eq_ignore_ascii_case("multipart/form-data"))
    {
        return false;
    }
    let mut boundary = None;
    for part in parts {
        let Some((name, value)) = part.trim().split_once('=') else {
            return false;
        };
        if name.trim().eq_ignore_ascii_case("boundary") {
            if boundary.is_some() {
                return false;
            }
            let value = value.trim();
            let (value, quoted) = if let Some(quoted) = value.strip_prefix('"') {
                let Some(value) = quoted.strip_suffix('"') else {
                    return false;
                };
                (value, true)
            } else {
                (value, false)
            };
            // RFC 2046 bchars; spaces and MIME separators require quotes.
            if value.is_empty()
                || value.len() > 70
                || value.ends_with(' ')
                || !value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || b"'+_-.".contains(&byte)
                        || (quoted && b" (),/:=?".contains(&byte))
                })
            {
                return false;
            }
            boundary = Some(value);
        }
    }
    boundary.is_some()
}

/// How the cache header of a route is set.
#[derive(Clone, Copy)]
struct CachePolicy {
    /// The route is marked `no_store`: the header is set whatever the handler said.
    forced: bool,
    /// The route is under `/api/`: the header is set unless the handler set one.
    api: bool,
}

/// Sets `Cache-Control: no-store` as the cache policy of the route says.
async fn set_cache_control(
    State(cache): State<CachePolicy>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // Forced routes replace any handler value; other API routes only fill a missing one.
    if cache.forced || (cache.api && !headers.contains_key(header::CACHE_CONTROL)) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

fn validate(method: Method, path: &PathTemplate, contract: &Contract) -> Result<(), RegistryError> {
    if let Some(error) = &contract.shape_error {
        return Err(RegistryError::InvalidShape(error.clone()));
    }
    let template = path.params();
    let declared: Vec<&str> = contract
        .path_params
        .iter()
        .map(|param| param.name)
        .collect();
    let mut sorted_declared = declared.clone();
    sorted_declared.sort_unstable();
    let mut sorted_template = template.clone();
    sorted_template.sort_unstable();
    if sorted_declared != sorted_template
        || contract
            .path_params
            .iter()
            .any(|param| param.kind == ParamType::StringArray)
    {
        return Err(RegistryError::PathParamMismatch(path.as_str().to_owned()));
    }
    let mut queries: Vec<&str> = contract
        .query_params
        .iter()
        .map(|param| param.name)
        .collect();
    queries.sort_unstable();
    if queries.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(RegistryError::DuplicateQueryParam(path.as_str().to_owned()));
    }
    if contract.query_params.iter().any(|field| {
        (field.kind == ParamType::StringArray) != (field.codec == QueryCodec::RepeatedKey)
            || (field.codec == QueryCodec::Csv && field.kind != ParamType::String)
    }) {
        return Err(RegistryError::InvalidQueryCodec(path.as_str().to_owned()));
    }
    if contract.raw_query && (contract.query_shape.is_some() || !contract.query_params.is_empty()) {
        return Err(RegistryError::InvalidQueryCodec(path.as_str().to_owned()));
    }
    if contract.success_statuses.is_empty()
        || contract
            .success_statuses
            .iter()
            .any(|status| !(200..=399).contains(status))
    {
        return Err(RegistryError::InvalidSuccessStatuses(
            path.as_str().to_owned(),
        ));
    }
    if method.is_safe() && contract.request_body != BodyKind::None {
        return Err(RegistryError::BodyOnSafeMethod(path.as_str().to_owned()));
    }
    let limits = contract.limits;
    if limits.timeout.is_zero()
        || (contract.request_body != BodyKind::None && limits.max_body_bytes == 0)
    {
        return Err(RegistryError::InvalidLimits(path.as_str().to_owned()));
    }
    let csrf_ok = match contract.csrf {
        Csrf::NotApplicable => method.is_safe(),
        Csrf::Required => !method.is_safe(),
        Csrf::SameOriginGet => method == Method::Get,
        Csrf::Exempt(reason) => !method.is_safe() && !reason.trim().is_empty(),
    };
    if csrf_ok {
        Ok(())
    } else {
        Err(RegistryError::CsrfMismatch(path.as_str().to_owned()))
    }
}
