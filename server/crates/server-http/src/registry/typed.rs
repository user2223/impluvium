// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Compiler-bound endpoint definitions. Request codecs and reply types produce the
//! erased contract; only the adapter can turn a successful reply into a response.

use std::future::Future;
use std::marker::PhantomData;

use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::{HeaderValue, header, request::Parts};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use server_api_types::{ErrorCode, TS};
use server_domain::policy::Policy;

use super::{
    BodyKind, Contract, HeaderSpec, Limits, Method, ParamType, RegistryError, ResponseKind, Route,
};
use crate::auth::{ExternalOrigin, SecurityContext};
use crate::error::HttpError;
use crate::extract::{ApiJson, ApiPath, ApiQuery};

mod sealed {
    pub trait Sealed {}
}

/// A request component, including its registry description.
pub trait PartsInput: sealed::Sealed + Send + Sync + 'static {
    /// The value delivered to the handler.
    type Value: Send;
    /// Adds this component's metadata.
    fn describe(contract: Contract) -> Contract;
    /// Extracts after the policy gate.
    fn extract(parts: &mut Parts) -> impl Future<Output = Result<Self::Value, HttpError>> + Send;
}

/// No path or query input.
pub struct Nothing;
impl sealed::Sealed for Nothing {}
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
pub trait PathValue: sealed::Sealed + DeserializeOwned + Send + Sync + 'static {
    /// The parameter's wire type.
    const KIND: ParamType;
}
impl sealed::Sealed for String {}
impl PathValue for String {
    const KIND: ParamType = ParamType::String;
}
impl sealed::Sealed for u32 {}
impl PathValue for u32 {
    const KIND: ParamType = ParamType::Integer;
}
impl sealed::Sealed for bool {}
impl PathValue for bool {
    const KIND: ParamType = ParamType::Boolean;
}

/// A validated UUID path value, preserving its spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uuid(pub String);
impl sealed::Sealed for Uuid {}
impl PathValue for Uuid {
    const KIND: ParamType = ParamType::Uuid;
}
impl<'de> Deserialize<'de> for Uuid {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.len() != 36
            || !value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return Err(serde::de::Error::custom("invalid UUID"));
        }
        Ok(Self(value))
    }
}

/// A single named path parameter, extracted by [`ApiPath`].
pub struct PathInput<T, N>(PhantomData<(T, N)>);
impl<T, N> sealed::Sealed for PathInput<T, N> {}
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
impl<T> sealed::Sealed for QueryInput<T> {}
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
pub struct RawQueryInput;
impl sealed::Sealed for RawQueryInput {}
impl PartsInput for RawQueryInput {
    type Value = Option<String>;
    fn describe(contract: Contract) -> Contract {
        contract
    }
    async fn extract(parts: &mut Parts) -> Result<Self::Value, HttpError> {
        Ok(parts.uri.query().map(str::to_owned))
    }
}

/// A body codec that describes and extracts the same type.
pub trait BodyInput: sealed::Sealed + Send + Sync + 'static {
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
impl<T> sealed::Sealed for JsonBody<T> {}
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
impl<T> sealed::Sealed for FormBody<T> {}
impl<T: TS + DeserializeOwned + Send + Sync + 'static> BodyInput for FormBody<T> {
    type Value = T;
    fn describe(contract: Contract) -> Contract {
        contract.request_body(BodyKind::Form).request_shape::<T>()
    }
    async fn extract(request: Request) -> Result<T, HttpError> {
        // Axum's form extractor requires an optional feature. Reuse its query decoder
        // after the bounded body extractor has read the URL-encoded bytes.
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
        let text =
            std::str::from_utf8(&bytes).map_err(|_| HttpError::new(ErrorCode::BadRequest))?;
        let uri = format!("/?{text}")
            .parse()
            .map_err(|_| HttpError::new(ErrorCode::BadRequest))?;
        axum::extract::Query::<T>::try_from_uri(&uri)
            .map(|value| value.0)
            .map_err(|_| HttpError::new(ErrorCode::BadRequest))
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
impl<T> sealed::Sealed for MultipartBody<T> {}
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
impl sealed::Sealed for BinaryBody {}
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

/// No endpoint-specific request headers or cookies. Authentication cookies are
/// consumed by the policy gate and represented by the admitted principal.
pub type NoHeaders = Nothing;
/// No handler-visible request cookies.
pub type NoCookies = Nothing;

/// Conditional object request headers and the GET/HEAD distinction.
pub struct ConditionalHeaders {
    /// The admitted conditional validator.
    pub if_none_match: Option<HeaderValue>,
    /// Whether the request is HEAD, so storage need not fetch bytes.
    pub head: bool,
}
impl sealed::Sealed for ConditionalHeaders {}
impl PartsInput for ConditionalHeaders {
    type Value = Self;
    fn describe(contract: Contract) -> Contract {
        contract.request_header(HeaderSpec::IfNoneMatch)
    }
    async fn extract(parts: &mut Parts) -> Result<Self, HttpError> {
        Ok(Self {
            if_none_match: parts.headers.get(header::IF_NONE_MATCH).cloned(),
            head: parts.method == axum::http::Method::HEAD,
        })
    }
}

/// A sealed success codec. Applications select these types in endpoint definitions;
/// they cannot implement a codec that returns arbitrary statuses or header maps.
pub trait Reply: sealed::Sealed + Send + 'static {
    /// Derives response statuses, shapes, headers and cookie requirements.
    fn contract(limits: Limits) -> Contract;
    /// Encodes the declared success variants.
    fn encode(self, origin: &ExternalOrigin) -> Result<Response, HttpError>;
}

/// JSON on 200, including JSON null when the DTO permits it.
pub struct JsonReply<T>(pub T);
impl<T> sealed::Sealed for JsonReply<T> {}
impl<T: TS + Serialize + Send + 'static> Reply for JsonReply<T> {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Json, &[200], limits).response_shape::<T>()
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        Ok(axum::Json(self.0).into_response())
    }
}
/// Empty 204.
pub struct NoContent;
impl sealed::Sealed for NoContent {}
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
impl<T> sealed::Sealed for JsonOrEmpty<T> {}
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
impl sealed::Sealed for Redirect {}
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
impl sealed::Sealed for TemporaryRedirect {}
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
impl<R> sealed::Sealed for WithSession<R> {}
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
    /// A matching conditional validator.
    NotModified(ObjectHeaders),
}
impl sealed::Sealed for ObjectReply {}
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
            Self::NotModified(headers) => (
                axum::http::StatusCode::NOT_MODIFIED.into_response(),
                headers,
            ),
        };
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, headers.content_type);
        response.headers_mut().insert(header::ETAG, headers.etag);
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, headers.cache_control);
        Ok(response)
    }
}

/// An emoji picture on 200. The media type and cache policy are fixed.
pub struct EmojiReply(pub Bytes);
impl sealed::Sealed for EmojiReply {}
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

/// A health probe's fixed JSON response. It has no client-exported DTO.
pub struct ProbeReply(pub(crate) &'static str);
impl sealed::Sealed for ProbeReply {}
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
impl sealed::Sealed for UnspecifiedJson {}
impl Reply for UnspecifiedJson {
    fn contract(limits: Limits) -> Contract {
        Contract::new(ResponseKind::Json, &[200], limits)
    }
    fn encode(self, _origin: &ExternalOrigin) -> Result<Response, HttpError> {
        match self {}
    }
}

/// An endpoint's complete typed request and success contract.
pub trait Endpoint: Send + Sync + 'static {
    /// Captured application state.
    type State: Clone + Send + Sync + 'static;
    /// The gate-admitted principal extractor.
    type Principal: FromRequestParts<(), Rejection = crate::auth::GateMissing> + Send + 'static;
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
    /// The erased metadata, produced from the typed components.
    fn contract() -> Contract;
}

/// Values that have passed the gate and endpoint-specific header extraction.
pub struct Context<E: Endpoint> {
    /// Captured state of this endpoint.
    pub state: E::State,
    /// The admitted caller; it cannot be omitted from the handler signature.
    pub principal: E::Principal,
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
/// A handler cannot return an arbitrary response.
///
/// ```compile_fail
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
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _: EmptyObject| async {
///     Ok(axum::response::Response::new(axum::body::Body::empty()))
/// });
/// ```
///
/// The body argument must match the endpoint codec.
///
/// ```compile_fail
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
/// let _ = bind::<Example>((), |_context: Context<Example>, (), (), _: String| async {
///     Ok(JsonReply(EmptyObject {}))
/// });
/// ```
///
/// The context carrying the gate-admitted principal cannot be omitted.
///
/// ```compile_fail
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
/// let _ = bind::<Example>((), |(), (), _: EmptyObject| async {
///     Ok(JsonReply(EmptyObject {}))
/// });
/// ```
pub fn bind<E: Endpoint>(
    state: E::State,
    handler: impl BoundHandler<E>,
) -> Result<Route, RegistryError> {
    Route::new(
        E::METHOD,
        E::PATH,
        E::policy(),
        E::contract(),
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
                    let principal = E::Principal::from_request_parts(&mut parts, &())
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
    Route::new(E::METHOD, E::PATH, E::policy(), E::contract(), || async {
        HttpError::new(ErrorCode::NotImplemented)
    })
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
            type Principal = $crate::auth::CurrentPrincipal;
            type Params = $params;
            type Query = $query;
            type Body = $body;
            type Headers = $headers;
            type Cookies = $cookies;
            type Reply = $reply;
            const METHOD: $crate::registry::Method = $method;
            const PATH: &'static str = $path;
            fn policy() -> $crate::domain::policy::Policy { $policy }
            fn contract() -> $crate::registry::Contract {
                let contract = <$reply as $crate::registry::typed::Reply>::contract($limits).csrf($csrf);
                let contract = <$params as $crate::registry::typed::PartsInput>::describe(contract);
                let contract = <$query as $crate::registry::typed::PartsInput>::describe(contract);
                let contract = <$body as $crate::registry::typed::BodyInput>::describe(contract);
                let contract = <$headers as $crate::registry::typed::PartsInput>::describe(contract);
                let contract = <$cookies as $crate::registry::typed::PartsInput>::describe(contract);
                $(let contract = $crate::endpoint!(@query contract, $codec($field $(, $kind)?));)*
                if $no_store { contract.no_store() } else { contract }
            }
        }
    };
    (@query $contract:ident, scalar($name:literal, $kind:expr)) => { $contract.query_param($name, $kind) };
    (@query $contract:ident, csv($name:literal)) => { $contract.csv_query_param($name) };
}

#[cfg(test)]
mod tests;
