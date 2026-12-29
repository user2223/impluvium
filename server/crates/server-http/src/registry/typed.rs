// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Compiler-bound endpoint definitions. Request codecs and reply types produce the
//! erased contract; only the adapter can turn a successful reply into a response.

use std::future::Future;
use std::marker::PhantomData;

use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::{HeaderValue, header, request::Parts};
use axum::response::sse::Sse;
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use server_api_types::{ErrorCode, TS};
use server_domain::policy::Policy;
use server_domain::ports::objects::ObjectContent;

use super::{
    BodyKind, Contract, Csrf, HeaderSpec, Limits, Method, ParamSpec, ParamType, RegistryError,
    ResponseKind, Route,
};
use crate::auth::{ClientIp, CurrentPrincipal, ExternalOrigin, SecurityContext};
use crate::error::HttpError;
use crate::extract::{ApiJson, ApiPath, ApiQuery};

mod sealed {
    pub trait Parts {}
    pub trait Body {}
    pub trait Path {}
    pub trait Reply {}
}

/// A request component, including its registry description.
pub trait PartsInput: sealed::Parts + Send + Sync + 'static {
    /// The value delivered to the handler.
    type Value: Send;
    /// Adds this component's metadata.
    fn describe(contract: Contract) -> Contract;
    /// Extracts after the policy gate.
    fn extract(parts: &mut Parts) -> impl Future<Output = Result<Self::Value, HttpError>> + Send;
}

/// No path or query input.
pub struct Nothing;
impl sealed::Parts for Nothing {}
impl sealed::Body for Nothing {}
impl PartsInput for Nothing {
    type Value = ();
    fn describe(contract: Contract) -> Contract {
        contract
    }
    async fn extract(_parts: &mut Parts) -> Result<(), HttpError> {
        Ok(())
    }
}

/// The name of a single path parameter.
pub trait PathName: Send + Sync + 'static {
    /// The template field name.
    const NAME: &'static str;
}
/// An `id` path parameter.
pub struct Id;
impl PathName for Id {
    const NAME: &'static str = "id";
}
/// An emoji `codepoint` path parameter.
pub struct Codepoint;
impl PathName for Codepoint {
    const NAME: &'static str = "codepoint";
}

/// A scalar path value whose wire type is known to the registry.
pub trait PathValue: sealed::Path + DeserializeOwned + Send + Sync + 'static {
    /// The parameter's wire type.
    const KIND: ParamType;
}
impl sealed::Path for String {}
impl PathValue for String {
    const KIND: ParamType = ParamType::String;
}
impl sealed::Path for u32 {}
impl PathValue for u32 {
    const KIND: ParamType = ParamType::Integer;
}
impl sealed::Path for bool {}
impl PathValue for bool {
    const KIND: ParamType = ParamType::Boolean;
}

/// A validated UUID path value, preserving its spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uuid(String);
impl Uuid {
    /// Validates a hyphenated UUID, preserving its spelling.
    pub fn new(value: String) -> Result<Self, HttpError> {
        if value.len() != 36
            || !value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return Err(HttpError::new(ErrorCode::InvalidPathParam));
        }
        Ok(Self(value))
    }

    /// The validated UUID text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl sealed::Path for Uuid {}
impl PathValue for Uuid {
    const KIND: ParamType = ParamType::Uuid;
}
impl<'de> Deserialize<'de> for Uuid {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(|_| serde::de::Error::custom("invalid UUID"))
    }
}

/// A single named path parameter, extracted by [`ApiPath`].
pub struct PathInput<T, N>(PhantomData<(T, N)>);
impl<T: PathValue, N: PathName> sealed::Parts for PathInput<T, N> {}
impl<T: PathValue, N: PathName> PartsInput for PathInput<T, N> {
    type Value = T;
    fn describe(contract: Contract) -> Contract {
        contract.path_param(N::NAME, T::KIND)
    }
    async fn extract(parts: &mut Parts) -> Result<T, HttpError> {
        ApiPath::<T>::from_request_parts(parts, &())
            .await
            .map(|value| value.0)
    }
}

/// A DTO query, extracted by [`ApiQuery`].
pub struct QueryInput<T>(PhantomData<T>);
impl<T: TS + DeserializeOwned + Send + Sync + 'static> sealed::Parts for QueryInput<T> {}
impl<T: TS + DeserializeOwned + Send + Sync + 'static> PartsInput for QueryInput<T> {
    type Value = T;
    fn describe(contract: Contract) -> Contract {
        contract.query_shape::<T>()
    }
    async fn extract(parts: &mut Parts) -> Result<T, HttpError> {
        ApiQuery::<T>::from_request_parts(parts, &())
            .await
            .map(|value| value.0)
    }
}

/// An opaque query used only by the legacy callback forwarding route.
pub(crate) struct RawQueryInput;
impl sealed::Parts for RawQueryInput {}
impl PartsInput for RawQueryInput {
    type Value = Option<String>;
    fn describe(contract: Contract) -> Contract {
        contract.raw_query()
    }
    async fn extract(parts: &mut Parts) -> Result<Self::Value, HttpError> {
        Ok(parts.uri.query().map(str::to_owned))
    }
}

/// A body codec that describes and extracts the same type.
pub trait BodyInput: sealed::Body + Send + Sync + 'static {
    /// The handler's body argument.
    type Value: Send;
    /// Adds the body kind and descriptor.
    fn describe(contract: Contract) -> Contract;
    /// Extracts after the route's body bounds have been applied.
    fn extract(request: Request) -> impl Future<Output = Result<Self::Value, HttpError>> + Send;
}
impl BodyInput for Nothing {
    type Value = ();
    fn describe(contract: Contract) -> Contract {
        contract
    }
    async fn extract(_request: Request) -> Result<(), HttpError> {
        Ok(())
    }
}

/// A JSON DTO body.
pub struct JsonBody<T>(PhantomData<T>);
impl<T: TS + DeserializeOwned + Send + Sync + 'static> sealed::Body for JsonBody<T> {}
impl<T: TS + DeserializeOwned + Send + Sync + 'static> BodyInput for JsonBody<T> {
    type Value = T;
    fn describe(contract: Contract) -> Contract {
        contract.request_body(BodyKind::Json).request_shape::<T>()
    }
    async fn extract(request: Request) -> Result<T, HttpError> {
        ApiJson::<T>::from_request(request, &())
            .await
            .map(|value| value.0)
    }
}

/// A URL-encoded form DTO.
pub struct FormBody<T>(PhantomData<T>);
impl<T: TS + DeserializeOwned + Send + Sync + 'static> sealed::Body for FormBody<T> {}
impl<T: TS + DeserializeOwned + Send + Sync + 'static> BodyInput for FormBody<T> {
    type Value = T;
    fn describe(contract: Contract) -> Contract {
        contract.request_body(BodyKind::Form).request_shape::<T>()
    }
    async fn extract(request: Request) -> Result<T, HttpError> {
        if !request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value.split(';').next().is_some_and(|mime| {
                    mime.trim()
                        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
                })
            })
        {
            return Err(HttpError::new(ErrorCode::UnsupportedMediaType));
        }
        let bytes = Bytes::from_request(request, &()).await.map_err(|error| {
            HttpError::new(if error.into_response().status().as_u16() == 413 {
                ErrorCode::PayloadTooLarge
            } else {
                ErrorCode::BadRequest
            })
        })?;
        crate::extract::decode_form(&bytes)
    }
}

/// Buffered multipart bytes with a typed form descriptor. The boundary and total
/// size have already been checked by the route; parsing fields belongs to the handler.
pub struct Multipart<T> {
    /// Complete bounded form bytes.
    pub bytes: Bytes,
    /// Validated multipart media type, including the boundary.
    pub content_type: HeaderValue,
    descriptor: PhantomData<T>,
}
/// A multipart body codec; the descriptor is never deserialized as JSON.
pub struct MultipartBody<T>(PhantomData<T>);
impl<T: TS + Send + Sync + 'static> sealed::Body for MultipartBody<T> {}
impl<T: TS + Send + Sync + 'static> BodyInput for MultipartBody<T> {
    type Value = Multipart<T>;
    fn describe(contract: Contract) -> Contract {
        contract
            .request_body(BodyKind::Multipart)
            .request_shape::<T>()
    }
    async fn extract(request: Request) -> Result<Self::Value, HttpError> {
        let content_type = request
            .headers()
            .get(header::CONTENT_TYPE)
            .cloned()
            .ok_or_else(|| HttpError::new(ErrorCode::BadRequest))?;
        let bytes = Bytes::from_request(request, &())
            .await
            .map_err(|_| HttpError::new(ErrorCode::BadRequest))?;
        Ok(Multipart {
            bytes,
            content_type,
            descriptor: PhantomData,
        })
    }
}

/// The raw upload codec, bounded by the registry before extraction.
pub struct BinaryBody;
impl sealed::Body for BinaryBody {}
impl BodyInput for BinaryBody {
    type Value = server_api_types::contracts::object::BinaryUpload;
    fn describe(contract: Contract) -> Contract {
        contract
            .request_body(BodyKind::Binary)
            .request_shape::<Self::Value>()
    }
    async fn extract(request: Request) -> Result<Self::Value, HttpError> {
        let bytes = Bytes::from_request(request, &())
            .await
            .map_err(|_| HttpError::new(ErrorCode::BadRequest))?;
        Ok(server_api_types::contracts::object::BinaryUpload {
            bytes: bytes.to_vec(),
        })
    }
}

/// The address of the client, as the policy gate has resolved it.
pub struct ClientAddress;
impl sealed::Parts for ClientAddress {}
impl PartsInput for ClientAddress {
    type Value = ClientIp;
    fn describe(contract: Contract) -> Contract {
        contract
    }
    async fn extract(parts: &mut Parts) -> Result<Self::Value, HttpError> {
        parts
            .extensions
            .get::<ClientIp>()
            .copied()
            .ok_or_else(|| HttpError::new(ErrorCode::InternalError))
    }
}

/// No endpoint-specific request headers or cookies. Authentication cookies are
/// consumed by the policy gate and represented by the admitted principal.
pub type NoHeaders = Nothing;
/// No handler-visible request cookies.
pub type NoCookies = Nothing;

/// Conditional object request headers and the GET/HEAD distinction.
pub struct ConditionalHeaders {
    /// The admitted conditional validator.
    pub if_none_match: Option<HeaderValue>,
    /// Proof of a HEAD request, so storage need not fetch bytes.
    pub head: Option<HeadRequest>,
}

/// Proof issued by the conditional headers extractor only for HEAD requests.
pub struct HeadRequest {
    _private: (),
}
impl sealed::Parts for ConditionalHeaders {}
impl PartsInput for ConditionalHeaders {
    type Value = Self;
    fn describe(contract: Contract) -> Contract {
        contract.request_header(HeaderSpec::IfNoneMatch)
    }
    async fn extract(parts: &mut Parts) -> Result<Self, HttpError> {
        Ok(Self {
            if_none_match: parts.headers.get(header::IF_NONE_MATCH).cloned(),
            head: if parts.method == axum::http::Method::HEAD {
                Some(HeadRequest { _private: () })
            } else {
                None
            },
        })
    }
}

/// A sealed success codec. Applications select these types in endpoint definitions;
/// they cannot implement a codec that returns arbitrary statuses or header maps.
pub trait Reply: sealed::Reply + Send + 'static {
    /// Derives response statuses, shapes, headers and cookie requirements.
    fn contract(limits: Limits) -> Contract;
    /// Encodes the declared success variants.
    fn encode(self, origin: &ExternalOrigin) -> Result<Response, HttpError>;
}

/// JSON on 200, including JSON null when the DTO permits it.
pub struct JsonReply<T>(pub T);
impl<T: TS + Serialize + Send + 'static> sealed::Reply for JsonReply<T> {}
impl<T: TS + Serialize + Send + 'static> Reply for JsonReply<T> {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Json, &[200], limits).response_shape::<T>()
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok(axum::Json(self.0).into_response())
    }
}

/// Plain text on 200.
pub struct TextReply(pub String);
impl sealed::Reply for TextReply {}
impl Reply for TextReply {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Text, &[200], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok(self.0.into_response())
    }
}

/// Empty 204.
pub struct NoContent;
impl sealed::Reply for NoContent {}
impl Reply for NoContent {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Empty, &[204], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok(axum::http::StatusCode::NO_CONTENT.into_response())
    }
}
/// JSON 200 or an empty 204; undefined is never encoded as JSON null.
pub enum JsonOrEmpty<T> {
    /// The selected JSON projection.
    Json(T),
    /// The update completed without a projection.
    Empty,
}
impl<T: TS + Serialize + Send + 'static> sealed::Reply for JsonOrEmpty<T> {}
impl<T: TS + Serialize + Send + 'static> Reply for JsonOrEmpty<T> {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::JsonOrEmpty, &[200, 204], limits).response_shape::<T>()
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok(match self {
            Self::Json(value) => axum::Json(value).into_response(),
            Self::Empty => axum::http::StatusCode::NO_CONTENT.into_response(),
        })
    }
}

/// A 302 redirect with a required, validated Location value.
pub struct Redirect(pub HeaderValue);
impl sealed::Reply for Redirect {}
impl Reply for Redirect {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Redirect, &[302], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok((axum::http::StatusCode::FOUND, [(header::LOCATION, self.0)]).into_response())
    }
}
/// A 307 redirect for the legacy callback, always uncached.
pub struct TemporaryRedirect(pub HeaderValue);
impl sealed::Reply for TemporaryRedirect {}
impl Reply for TemporaryRedirect {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Redirect, &[307], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok((
            axum::http::StatusCode::TEMPORARY_REDIRECT,
            [
                (header::LOCATION, self.0),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
        )
            .into_response())
    }
}

/// The only session cookie operations available to a handler.
pub enum SessionAction {
    /// Store or rotate a URL-safe credential.
    Set {
        /// The credential; never log it.
        token: String,
        /// Lifetime in seconds.
        max_age_secs: u32,
    },
    /// Remove the session cookie.
    Clear,
}
/// A successful sign-in reply must explicitly choose its cookie action.
pub struct WithSession<R>(pub R, pub SessionAction);
impl<R: Reply> sealed::Reply for WithSession<R> {}
impl<R: Reply> Reply for WithSession<R> {
    fn contract(limits: Limits) -> Contract {
        R::contract(limits).sets_session_cookie()
    }
    fn encode(self, origin: &ExternalOrigin) -> Result<Response, HttpError> {
        let value = match self.1 {
            SessionAction::Set {
                token,
                max_age_secs,
            } => crate::auth::set_session_cookie(origin, &token, max_age_secs)
                .map_err(|_| HttpError::new(ErrorCode::InternalError))?,
            SessionAction::Clear => crate::auth::clear_session_cookie(origin),
        };
        let mut response = self.0.encode(origin)?;
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_str(&value).map_err(|_| HttpError::new(ErrorCode::InternalError))?,
        );
        Ok(response)
    }
}

/// The permitted headers of an object download, including a conditional answer.
pub struct ObjectHeaders {
    /// Object media type.
    pub content_type: HeaderValue,
    /// Object validator; an empty validator is permitted.
    pub etag: HeaderValue,
    /// Explicit object cache directive.
    pub cache_control: HeaderValue,
}
/// Binary 200 or empty 304. No arbitrary status or headers can be supplied.
pub enum ObjectReply {
    /// Downloaded bytes and their metadata.
    Downloaded(Bytes, ObjectHeaders),
    /// The parts of an object. The next one is read when the connection has room for it.
    Streamed(Box<dyn ObjectContent>, ObjectHeaders),
    /// HEAD metadata and the full representation length, without fetching bytes.
    Head {
        /// Proof that this response answers a HEAD request.
        request: HeadRequest,
        /// Length of the representation a GET would return.
        content_length: u64,
        /// The same metadata as a successful GET.
        headers: ObjectHeaders,
    },
    /// A matching conditional validator.
    NotModified {
        /// Length of the selected representation, as a GET 200 would report it.
        content_length: u64,
        /// The same validators and cache policy as a successful GET.
        headers: ObjectHeaders,
    },
}
impl sealed::Reply for ObjectReply {}
impl Reply for ObjectReply {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::BinaryOrEmpty, &[200, 304], limits)
            .response_shape::<server_api_types::contracts::object::ObjectDownload>()
            .response_header(HeaderSpec::Etag)
            .response_header(HeaderSpec::CacheControl)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        let (mut response, headers) = match self {
            Self::Downloaded(bytes, headers) => (Response::new(Body::from(bytes)), headers),
            Self::Streamed(content, headers) => {
                let content_length = content.metadata().size;
                // An error ends the answer before its length is reached, so nobody takes it for
                // the whole object.
                let parts = stream::unfold(Some(content), |content| async move {
                    let mut content = content?;
                    let part = content.next().await;
                    match part {
                        Ok(part) => part.map(|part| (Ok(Bytes::from(part)), Some(content))),
                        Err(error) => Some((Err(error), None)),
                    }
                });
                let mut response = Response::new(Body::from_stream(parts));
                response
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(content_length));
                (response, headers)
            }
            Self::Head {
                request: _,
                content_length,
                headers,
            } => {
                let mut response = Response::new(Body::empty());
                response
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(content_length));
                (response, headers)
            }
            Self::NotModified {
                content_length,
                headers,
            } => {
                let mut response = axum::http::StatusCode::NOT_MODIFIED.into_response();
                // Axum would otherwise infer zero from the empty response body.
                response
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(content_length));
                (response, headers)
            }
        };
        if response.status() != axum::http::StatusCode::NOT_MODIFIED {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, headers.content_type);
        }
        response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        response.headers_mut().insert(header::ETAG, headers.etag);
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, headers.cache_control);
        Ok(response)
    }
}

/// An emoji picture on 200. The media type and cache policy are fixed.
pub struct EmojiReply(Bytes);
impl EmojiReply {
    /// Encodes an SVG from the trusted emoji asset collection.
    pub(crate) fn new(bytes: Bytes) -> Self {
        Self(bytes)
    }
}
impl sealed::Reply for EmojiReply {}
impl Reply for EmojiReply {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Stream, &[200], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok((
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "private, max-age=31536000"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            self.0,
        )
            .into_response())
    }
}

/// An open stream of server-sent events on 200.
pub struct EventReply(Response);
impl EventReply {
    /// Takes the stream together with its comments.
    pub(crate) fn new<S>(events: Sse<S>) -> Self
    where
        Sse<S>: IntoResponse,
    {
        Self(events.into_response())
    }
}
impl sealed::Reply for EventReply {}
impl Reply for EventReply {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Stream, &[200], limits)
            .response_header(HeaderSpec::CacheControl)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        let Self(mut response) = self;
        // Asks nginx to pass every event on at once. The other headers are there.
        response
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
        Ok(response)
    }
}

/// A health probe's fixed JSON response. It has no client-exported DTO.
pub struct ProbeReply(pub(crate) &'static str);
impl sealed::Reply for ProbeReply {}
impl Reply for ProbeReply {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Json, &[200], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok((
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            self.0,
        )
            .into_response())
    }
}
/// An unimplemented, client-excluded JSON contract without a defined success DTO.
/// There is deliberately no constructible success value.
pub enum UnspecifiedJson {}
impl sealed::Reply for UnspecifiedJson {}
impl Reply for UnspecifiedJson {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Json, &[200], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        match self {}
    }
}

/// An endpoint's typed request, reply and required admission options. This trait
/// is open to implementations; the adapter derives its contract from sealed codecs
/// and always supplies the gate's CurrentPrincipal.
///
/// Hand-written endpoints must provide a policy, just like macro declarations.
///
/// ```no_run
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method, ParamSpec};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// struct ManualExample;
/// impl Endpoint for ManualExample {
///     type State = ();
///     type Params = Nothing;
///     type Query = Nothing;
///     type Body = JsonBody<EmptyObject>;
///     type Headers = NoHeaders;
///     type Cookies = NoCookies;
///     type Reply = JsonReply<EmptyObject>;
///     const METHOD: Method = Method::Post;
///     const PATH: &'static str = "/example";
///     const CSRF: Csrf = Csrf::Required;
///     const NO_STORE: bool = false;
///     const QUERY_FIELDS: &'static [ParamSpec] = &[];
///     fn policy() -> Policy { Policy::public("documentation example").unwrap() }
///     fn limits() -> Limits { Limits::new(1024, Duration::from_secs(5)) }
/// }
/// let _ = bind::<ManualExample>((), |_context: Context<ManualExample>, (), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// Removing only the policy makes this implementation incomplete.
///
/// ```compile_fail,E0046
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method, ParamSpec};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// struct ManualExample;
/// impl Endpoint for ManualExample {
///     type State = ();
///     type Params = Nothing;
///     type Query = Nothing;
///     type Body = JsonBody<EmptyObject>;
///     type Headers = NoHeaders;
///     type Cookies = NoCookies;
///     type Reply = JsonReply<EmptyObject>;
///     const METHOD: Method = Method::Post;
///     const PATH: &'static str = "/example";
///     const CSRF: Csrf = Csrf::Required;
///     const NO_STORE: bool = false;
///     const QUERY_FIELDS: &'static [ParamSpec] = &[];
///     fn limits() -> Limits { Limits::new(1024, Duration::from_secs(5)) }
/// }
/// let _ = bind::<ManualExample>((), |_context: Context<ManualExample>, (), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
pub trait Endpoint: Send + Sync + 'static {
    /// Captured application state.
    type State: Clone + Send + Sync + 'static;
    /// Typed path input.
    type Params: PartsInput;
    /// Typed query input.
    type Query: PartsInput;
    /// Typed request body.
    type Body: BodyInput;
    /// Permitted request headers.
    type Headers: PartsInput;
    /// Handler-visible cookies, separate from gate authentication.
    type Cookies: PartsInput;
    /// The only successful reply type.
    type Reply: Reply;
    /// Method.
    const METHOD: Method;
    /// Template.
    const PATH: &'static str;
    /// Admission policy.
    fn policy() -> Policy;
    /// Size and time bounds, checked when the route is built.
    fn limits() -> Limits;
    /// Cross-site request forgery handling.
    const CSRF: Csrf;
    /// Whether every response must be uncached.
    const NO_STORE: bool;
    /// Query field names and their wire codecs.
    const QUERY_FIELDS: &'static [ParamSpec];
}

// Endpoint implementations supply options only. They cannot override the contract
// derived from the sealed codecs used by the adapter.
fn endpoint_contract<E: Endpoint>() -> Contract {
    let contract = E::Reply::contract(E::limits()).csrf(E::CSRF);
    let contract = E::Params::describe(contract);
    let contract = E::Query::describe(contract);
    let contract = E::Body::describe(contract);
    let contract = E::Headers::describe(contract);
    let mut contract = E::Cookies::describe(contract);
    for field in E::QUERY_FIELDS {
        contract = contract.query_field(*field);
    }
    if E::NO_STORE {
        contract.no_store()
    } else {
        contract
    }
}

/// Values that have passed the gate and endpoint-specific header extraction.
pub struct Context<E: Endpoint> {
    /// Captured state of this endpoint.
    pub state: E::State,
    /// The admitted caller; it cannot be omitted from the handler signature.
    pub principal: CurrentPrincipal,
    /// Declared request headers.
    pub headers: <E::Headers as PartsInput>::Value,
    /// Declared request cookies.
    pub cookies: <E::Cookies as PartsInput>::Value,
}

/// The decoded path argument of an endpoint.
pub type ParamsOf<E> = <<E as Endpoint>::Params as PartsInput>::Value;
/// The decoded query argument of an endpoint.
pub type QueryOf<E> = <<E as Endpoint>::Query as PartsInput>::Value;
/// The decoded body argument of an endpoint.
pub type BodyOf<E> = <<E as Endpoint>::Body as BodyInput>::Value;

/// A handler whose complete signature matches one endpoint.
pub trait BoundHandler<E: Endpoint>: Clone + Send + Sync + 'static {
    /// Invokes the checked handler.
    fn call(
        &self,
        context: Context<E>,
        params: ParamsOf<E>,
        query: QueryOf<E>,
        body: BodyOf<E>,
    ) -> impl Future<Output = Result<E::Reply, HttpError>> + Send;
}
impl<E, H, F> BoundHandler<E> for H
where
    E: Endpoint,
    H: Fn(Context<E>, ParamsOf<E>, QueryOf<E>, BodyOf<E>) -> F + Clone + Send + Sync + 'static,
    F: Future<Output = Result<E::Reply, HttpError>> + Send,
{
    async fn call(
        &self,
        context: Context<E>,
        params: ParamsOf<E>,
        query: QueryOf<E>,
        body: BodyOf<E>,
    ) -> Result<E::Reply, HttpError> {
        self(context, params, query, body).await
    }
}

/// Checks the handler before erasing it to the registry's method router.
///
/// A matching handler compiles with the same prelude as the rejected examples.
/// Stable rustdoc may treat error codes as documentation only; each negative
/// example therefore changes only its intended defect from a compiling twin.
///
/// ```no_run
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// A handler cannot return an arbitrary response.
///
/// ```compile_fail,E0271
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _body: EmptyObject| async move {
///     Ok(axum::response::Response::new(axum::body::Body::empty()))
/// }).unwrap();
/// ```
///
/// The body argument must match the endpoint codec.
///
/// ```compile_fail,E0631
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _body: String| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// Omitting the context carrying the gate-admitted principal leaves only three
/// handler arguments, so the closure has the wrong arity.
///
/// ```compile_fail,E0593
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |(), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// The captured state must match the endpoint.
///
/// ```compile_fail,E0308
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>(String::new(), |_context: Context<Example>, (), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// The path argument must match the declared path codec.
///
/// ```compile_fail,E0631
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, _: String, (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// The query argument must match the declared query codec.
///
/// ```compile_fail,E0631
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), _: String, _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// ```
///
/// A handler cannot select an undeclared success status.
///
/// ```compile_fail,E0271
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _body: EmptyObject| async move {
///     Ok((axum::http::StatusCode::CREATED, JsonReply(EmptyObject {})))
/// }).unwrap();
/// ```
///
/// A raw handler cannot bypass the typed adapter through the route constructor.
///
/// ```compile_fail,E0624
/// # use std::time::Duration;
/// # use server_http::registry::{Csrf, Limits, Method};
/// # use server_http::registry::typed::*;
/// # use server_http::api_types::contracts::EmptyObject;
/// # use server_http::domain::policy::Policy;
/// # server_http::endpoint! {
/// #     Example {
/// #         state: (), params: Nothing, query: Nothing,
/// #         body: JsonBody<EmptyObject>, headers: NoHeaders, cookies: NoCookies,
/// #         reply: JsonReply<EmptyObject>, method: Method::Post, path: "/example",
/// #         policy: Policy::public("documentation example").unwrap(),
/// #         limits: Limits::new(1024, Duration::from_secs(5)),
/// #         csrf: Csrf::Required, no_store: false, query_fields: [],
/// #     }
/// # }
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _body: EmptyObject| async move {
///     Ok(JsonReply(EmptyObject {}))
/// }).unwrap();
/// let _ = server_http::registry::Route::new(
///     Method::Post,
///     "/example",
///     Example::policy(),
///     <JsonReply<EmptyObject> as Reply>::contract(Limits::new(1024, Duration::from_secs(5)))
///         .csrf(Csrf::Required),
///     || async move { axum::http::StatusCode::NO_CONTENT },
/// );
/// ```
pub fn bind<E: Endpoint>(
    state: E::State,
    handler: impl BoundHandler<E>,
) -> Result<Route, RegistryError> {
    Route::new(
        E::METHOD,
        E::PATH,
        E::policy(),
        endpoint_contract::<E>(),
        move |request: Request| {
            let state = state.clone();
            let handler = handler.clone();
            async move {
                let result = async {
                    let (mut parts, body) = request.into_parts();
                    let security = parts
                        .extensions
                        .get::<std::sync::Arc<SecurityContext>>()
                        .cloned()
                        .ok_or_else(|| HttpError::new(ErrorCode::InternalError))?;
                    let principal = CurrentPrincipal::from_request_parts(&mut parts, &())
                        .await
                        .map_err(|_| HttpError::new(ErrorCode::InternalError))?;
                    let headers = E::Headers::extract(&mut parts).await?;
                    let cookies = E::Cookies::extract(&mut parts).await?;
                    let params = E::Params::extract(&mut parts).await?;
                    let query = E::Query::extract(&mut parts).await?;
                    let body = E::Body::extract(Request::from_parts(parts, body)).await?;
                    handler
                        .call(
                            Context {
                                state,
                                principal,
                                headers,
                                cookies,
                            },
                            params,
                            query,
                            body,
                        )
                        .await?
                        .encode(security.origin())
                }
                .await;
                result.into_response()
            }
        },
    )
}

/// Registers only the common missing-implementation error. It preserves gate-first
/// behavior without extracting DTOs or admitting an untyped successful handler.
pub fn placeholder<E: Endpoint>() -> Result<Route, RegistryError> {
    Route::new(
        E::METHOD,
        E::PATH,
        E::policy(),
        endpoint_contract::<E>(),
        || async { HttpError::new(ErrorCode::NotImplemented) },
    )
}

/// Declares an endpoint. Body/reply codecs generate their own shape, encoding,
/// status, header and cookie metadata; route options cannot override those.
#[macro_export]
macro_rules! endpoint {
    ($vis:vis $name:ident {
        state: $state:ty,
        params: $params:ty,
        query: $query:ty,
        body: $body:ty,
        headers: $headers:ty,
        cookies: $cookies:ty,
        reply: $reply:ty,
        method: $method:expr,
        path: $path:expr,
        policy: $policy:expr,
        limits: $limits:expr,
        csrf: $csrf:expr,
        no_store: $no_store:expr,
        query_fields: [$($codec:ident($field:literal $(, $kind:expr)?)),* $(,)?] $(,)?
    }) => {
        $vis struct $name;
        impl $crate::registry::typed::Endpoint for $name {
            type State = $state;
            type Params = $params;
            type Query = $query;
            type Body = $body;
            type Headers = $headers;
            type Cookies = $cookies;
            type Reply = $reply;
            const METHOD: $crate::registry::Method = $method;
            const PATH: &'static str = $path;
            const CSRF: $crate::registry::Csrf = $csrf;
            const NO_STORE: bool = $no_store;
            const QUERY_FIELDS: &'static [$crate::registry::ParamSpec] = &[
                $($crate::endpoint!(@query $codec($field $(, $kind)?))),*
            ];
            fn policy() -> $crate::domain::policy::Policy { $policy }
            fn limits() -> $crate::registry::Limits { $limits }
        }
    };
    (@query scalar($name:literal, $kind:expr)) => {
        $crate::registry::ParamSpec {
            name: $name, kind: $kind, codec: $crate::registry::QueryCodec::Scalar,
        }
    };
    (@query repeated($name:literal)) => {
        $crate::registry::ParamSpec {
            name: $name,
            kind: $crate::registry::ParamType::StringArray,
            codec: $crate::registry::QueryCodec::RepeatedKey,
        }
    };
    (@query csv($name:literal)) => {
        $crate::registry::ParamSpec {
            name: $name,
            kind: $crate::registry::ParamType::String,
            codec: $crate::registry::QueryCodec::Csv,
        }
    };
}

#[cfg(test)]
mod tests;
