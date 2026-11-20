// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::to_bytes;
use axum::http::{HeaderMap, StatusCode};
use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::auth::OidcLogoutForm;
use server_api_types::contracts::news::{NewsCreateForm, NewsQuery};
use server_api_types::contracts::object::BinaryUpload;
use server_domain::credential::NoCredentials;
use server_domain::policy::{Policy, Requirement};
use server_domain::principal::Principal;
use tower::ServiceExt;

use super::*;
use crate::auth::{PeerAddress, Scheme};
use crate::proxy::TrustedProxies;
use crate::registry::{Csrf, Registry};

macro_rules! fixture {
    ($name:ident, $method:ident, $params:ty, $query:ty, $body:ty, $headers:ty, $reply:ty, $policy:expr, $csrf:expr, [$($fields:tt)*] $(,)?) => {
        crate::endpoint! {
            $name {
                state: Arc<AtomicUsize>,
                params: $params,
                query: $query,
                body: $body,
                headers: $headers,
                cookies: NoCookies,
                reply: $reply,
                method: Method::$method,
                path: "/api/fixture/{id}",
                policy: $policy,
                limits: Limits::new(128, Duration::from_secs(5)),
                csrf: $csrf,
                no_store: false,
                query_fields: [$($fields)*],
            }
        }
    };
}

fn public() -> Policy {
    Policy::public("typed handler fixture").unwrap()
}
const EXEMPT: Csrf = Csrf::Exempt("fixture without cookie-authenticated writes");
fixture!(
    Json,
    Post,
    PathInput<String, Id>,
    Nothing,
    JsonBody<EmptyObject>,
    NoHeaders,
    JsonReply<EmptyObject>,
    public(),
    EXEMPT,
    [],
);
fixture!(
    Empty,
    Post,
    PathInput<String, Id>,
    Nothing,
    Nothing,
    NoHeaders,
    NoContent,
    public(),
    EXEMPT,
    [],
);
fixture!(
    Cookie,
    Get,
    PathInput<String, Id>,
    Nothing,
    Nothing,
    NoHeaders,
    WithSession<Redirect>,
    public(),
    Csrf::NotApplicable,
    [],
);
fixture!(
    Download,
    Get,
    PathInput<String, Id>,
    Nothing,
    Nothing,
    ConditionalHeaders,
    ObjectReply,
    public(),
    Csrf::NotApplicable,
    [],
);
fixture!(
    Upload,
    Post,
    PathInput<String, Id>,
    Nothing,
    MultipartBody<NewsCreateForm>,
    NoHeaders,
    NoContent,
    public(),
    EXEMPT,
    [],
);
fixture!(
    Binary,
    Post,
    PathInput<String, Id>,
    Nothing,
    BinaryBody,
    NoHeaders,
    NoContent,
    public(),
    EXEMPT,
    [],
);
fixture!(
    Query,
    Get,
    PathInput<String, Id>,
    QueryInput<NewsQuery>,
    Nothing,
    NoHeaders,
    JsonReply<NewsQuery>,
    public(),
    Csrf::NotApplicable,
    [scalar("tags", ParamType::StringArray), scalar("limit", ParamType::String), scalar("order", ParamType::String)],
);
fixture!(
    Protected,
    Post,
    PathInput<String, Id>,
    Nothing,
    JsonBody<EmptyObject>,
    NoHeaders,
    NoContent,
    Policy::protected(Requirement::authenticated()),
    Csrf::Required,
    [],
);
fixture!(
    UuidRoute,
    Get,
    PathInput<Uuid, Id>,
    Nothing,
    Nothing,
    NoHeaders,
    NoContent,
    public(),
    Csrf::NotApplicable,
    [],
);
fixture!(
    Form,
    Post,
    PathInput<String, Id>,
    Nothing,
    FormBody<OidcLogoutForm>,
    NoHeaders,
    NoContent,
    public(),
    EXEMPT,
    [],
);
fixture!(
    Mixed,
    Get,
    PathInput<String, Id>,
    Nothing,
    Nothing,
    NoHeaders,
    JsonOrEmpty<EmptyObject>,
    public(),
    Csrf::NotApplicable,
    [],
);

fn router(route: Route) -> Router {
    let mut registry = Registry::new();
    registry.register(route).unwrap();
    crate::router::build(
        registry,
        SecurityContext::new(
            ExternalOrigin::new(Scheme::Https, "example.test", None).unwrap(),
            TrustedProxies::default(),
            Arc::new(NoCredentials),
        ),
    )
    .into_router()
}

fn state() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

fn send(
    router: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &'static str,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::from(body)).unwrap();
    request
        .extensions_mut()
        .insert(PeerAddress(([192, 0, 2, 1], 4000).into()));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let response = router.clone().oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            (
                parts.status,
                parts.headers,
                to_bytes(body, 8192).await.unwrap().to_vec(),
            )
        })
}

#[test]
fn json_handler_receives_state_principal_path_and_typed_body() {
    let state = state();
    let router = router(
        bind::<Json>(
            state.clone(),
            |context: Context<Json>, id: String, (), body: EmptyObject| async move {
                assert_eq!(context.principal.principal(), &Principal::Anonymous);
                assert_eq!(id, "decoded id");
                context.state.fetch_add(1, Ordering::SeqCst);
                Ok(JsonReply(body))
            },
        )
        .unwrap(),
    );
    let (status, headers, bytes) = send(
        &router,
        "POST",
        "/api/fixture/decoded%20id",
        &[("content-type", "application/json")],
        "{}",
    );
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(bytes, b"{}");
    assert_eq!(state.load(Ordering::SeqCst), 1);
    assert_eq!(
        send(&router, "POST", "/api/fixture/item", &[], "{}",).0,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("content-type", "application/json")],
            "invalid",
        )
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(state.load(Ordering::SeqCst), 1);
}

#[test]
fn empty_reply_is_204_without_a_json_body() {
    let router = router(
        bind::<Empty>(
            state(),
            |_context: Context<Empty>, _: String, (), ()| async { Ok(NoContent) },
        )
        .unwrap(),
    );
    let (status, headers, bytes) = send(&router, "POST", "/api/fixture/item", &[], "");
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!headers.contains_key(header::CONTENT_TYPE));
    assert!(bytes.is_empty());
}

#[test]
fn redirect_cookie_actions_use_the_origin_and_force_no_store() {
    for clear in [false, true] {
        let router = router(
            bind::<Cookie>(
                state(),
                move |_context: Context<Cookie>, _: String, (), ()| async move {
                    let action = if clear {
                        SessionAction::Clear
                    } else {
                        SessionAction::Set {
                            token: "secret".to_owned(),
                            max_age_secs: 60,
                        }
                    };
                    Ok(WithSession(
                        Redirect(HeaderValue::from_static("/signed-in")),
                        action,
                    ))
                },
            )
            .unwrap(),
        );
        let (status, headers, bytes) = send(&router, "GET", "/api/fixture/item", &[], "");
        assert_eq!(status, StatusCode::FOUND);
        assert_eq!(headers[header::LOCATION], "/signed-in");
        let cookie = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.starts_with("__Host-impluvium_session="));
        assert!(cookie.contains("Path=/; HttpOnly; SameSite=Lax; Secure"));
        assert!(cookie.contains(if clear { "Max-Age=0" } else { "Max-Age=60" }));
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert!(bytes.is_empty());
    }
}

#[test]
fn binary_and_conditional_answers_keep_only_declared_headers() {
    let router = router(
        bind::<Download>(
            state(),
            |context: Context<Download>, _: String, (), ()| async move {
                let headers = ObjectHeaders {
                    content_type: HeaderValue::from_static("image/png"),
                    etag: HeaderValue::from_static("hash"),
                    cache_control: HeaderValue::from_static("private, max-age=60"),
                };
                Ok(if context.headers.if_none_match.is_some() {
                    ObjectReply::NotModified(headers)
                } else {
                    ObjectReply::Downloaded(
                        Bytes::from_static(if context.headers.head { b"" } else { b"image" }),
                        headers,
                    )
                })
            },
        )
        .unwrap(),
    );
    for (method, conditional, expected, expected_body) in [
        ("GET", false, StatusCode::OK, b"image".as_slice()),
        ("GET", true, StatusCode::NOT_MODIFIED, b"".as_slice()),
        ("HEAD", false, StatusCode::OK, b"".as_slice()),
    ] {
        let request_headers = if conditional {
            vec![("if-none-match", "hash")]
        } else {
            vec![]
        };
        let (status, headers, bytes) =
            send(&router, method, "/api/fixture/item", &request_headers, "");
        assert_eq!(status, expected);
        assert_eq!(headers[header::ETAG], "hash");
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=60");
        assert_eq!(bytes, expected_body);
    }
}

#[test]
fn multipart_handler_receives_bounded_bytes_and_boundary() {
    let state = state();
    let router = router(
        bind::<Upload>(
            state.clone(),
            |context: Context<Upload>, _: String, (), form: Multipart<NewsCreateForm>| async move {
                assert_eq!(form.content_type, "multipart/form-data; boundary=sample");
                assert_eq!(form.bytes.as_ref(), b"--sample--\r\n");
                context.state.fetch_add(1, Ordering::SeqCst);
                Ok(NoContent)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("content-type", "multipart/form-data; boundary=sample")],
            "--sample--\r\n",
        )
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("content-type", "multipart/form-data")],
            "invalid",
        )
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[
                ("content-type", "multipart/form-data; boundary=sample"),
                ("content-length", "129")
            ],
            "",
        )
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(state.load(Ordering::SeqCst), 1);
}

#[test]
fn raw_upload_handler_receives_the_binary_descriptor() {
    let router = router(
        bind::<Binary>(
            state(),
            |_context: Context<Binary>, _: String, (), body: BinaryUpload| async move {
                assert_eq!(body.bytes, b"raw bytes");
                Ok(NoContent)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        send(&router, "POST", "/api/fixture/item", &[], "raw bytes",).0,
        StatusCode::NO_CONTENT
    );
}

#[test]
fn form_body_uses_url_encoding_and_rejects_other_media_types() {
    let router = router(
        bind::<Form>(
            state(),
            |_context: Context<Form>, _: String, (), body: OidcLogoutForm| async move {
                assert_eq!(body.logout_token, "a+b c");
                Ok(NoContent)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[(
                "content-type",
                "application/x-www-form-urlencoded; charset=utf-8"
            )],
            "logout_token=a%2Bb+c",
        )
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("content-type", "application/json")],
            "{}",
        )
        .0,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
}

#[test]
fn json_or_empty_reply_selects_its_status_and_encoding() {
    let router = router(
        bind::<Mixed>(
            state(),
            |_context: Context<Mixed>, id: String, (), ()| async move {
                Ok(if id == "empty" {
                    JsonOrEmpty::Empty
                } else {
                    JsonOrEmpty::Json(EmptyObject {})
                })
            },
        )
        .unwrap(),
    );
    let (status, headers, body) = send(&router, "GET", "/api/fixture/item", &[], "");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(body, b"{}");
    let (status, headers, body) = send(&router, "GET", "/api/fixture/empty", &[], "");
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!headers.contains_key(header::CONTENT_TYPE));
    assert!(body.is_empty());
}

#[test]
fn repeated_query_arrays_accept_singletons_and_normalize_empty_lists() {
    let router = router(
        bind::<Query>(
            state(),
            |_context: Context<Query>, _: String, query: NewsQuery, ()| async move {
                Ok(JsonReply(query))
            },
        )
        .unwrap(),
    );
    for (query, expected) in [
        ("tags=x", serde_json::json!({"tags":["x"]})),
        (
            "tags=one&tags=two&tags=one",
            serde_json::json!({"tags":["one","two","one"]}),
        ),
        (
            "tags=a%2Cb&tags=c+d",
            serde_json::json!({"tags":["a,b","c d"]}),
        ),
        ("", serde_json::json!({})),
        ("tags=", serde_json::json!({})),
        ("unknown=x&unknown=y", serde_json::json!({})),
        (
            "limit=2&order=asc",
            serde_json::json!({"limit":"2","order":"asc"}),
        ),
    ] {
        let (status, _, body) = send(
            &router,
            "GET",
            &format!("/api/fixture/item?{query}"),
            &[],
            "",
        );
        assert_eq!(status, StatusCode::OK, "{query}");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            expected
        );
    }
    for query in ["limit=1&limit=2", "order=invalid"] {
        assert_eq!(
            send(
                &router,
                "GET",
                &format!("/api/fixture/item?{query}"),
                &[],
                "",
            )
            .0,
            StatusCode::BAD_REQUEST
        );
    }
}

#[test]
fn gate_runs_before_body_extraction_and_handler() {
    let state = state();
    let router = router(
        bind::<Protected>(
            state.clone(),
            |context: Context<Protected>, _: String, (), _: EmptyObject| async move {
                context.state.fetch_add(1, Ordering::SeqCst);
                Ok(NoContent)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[
                ("content-type", "application/json"),
                ("origin", "https://example.test")
            ],
            "bad json",
        )
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(state.load(Ordering::SeqCst), 0);
}

#[test]
fn placeholder_skips_typed_dto_extraction_and_still_uses_the_gate() {
    let router = router(placeholder::<Json>().unwrap());
    assert_eq!(
        send(&router, "POST", "/api/fixture/item", &[], "invalid json",).0,
        StatusCode::NOT_IMPLEMENTED
    );
    let router = self::router(placeholder::<Protected>().unwrap());
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("origin", "https://example.test")],
            "invalid json",
        )
        .0,
        StatusCode::UNAUTHORIZED
    );
}

#[test]
fn uuid_path_is_validated_before_handler() {
    let router = router(
        bind::<UuidRoute>(
            state(),
            |_context: Context<UuidRoute>, id: Uuid, (), ()| async move {
                assert_eq!(id.0, "00000000-0000-0000-0000-000000000000");
                Ok(NoContent)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        send(&router, "GET", "/api/fixture/invalid", &[], "",).0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(
            &router,
            "GET",
            "/api/fixture/00000000-0000-0000-0000-000000000000",
            &[],
            "",
        )
        .0,
        StatusCode::NO_CONTENT
    );
}

#[test]
fn erased_contract_refuses_array_path_parameters() {
    let contract = Contract::new(
        ResponseKind::Empty,
        &[204],
        Limits::new(0, Duration::from_secs(1)),
    )
    .path_param("id", ParamType::StringArray);
    assert!(matches!(
        Route::new(Method::Get, "/array/{id}", public(), contract, || async {
            StatusCode::NO_CONTENT
        }),
        Err(RegistryError::PathParamMismatch(_))
    ));
}
