// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::to_bytes;
use axum::http::{HeaderMap, StatusCode};
use futures_util::StreamExt;
use server_api_types::contracts::EmptyObject;
use server_api_types::contracts::admin_company::AdminCompanyImageForm;
use server_api_types::contracts::auth::OidcLogoutForm;
use server_api_types::contracts::news::NewsQuery;
use server_api_types::contracts::object::BinaryUpload;
use server_api_types::enums::SortOrder;
use server_domain::credential::{BoxFuture, NoCredentials};
use server_domain::object::{ObjectPurpose, ObjectVisibility};
use server_domain::policy::{Policy, Requirement};
use server_domain::ports::library::ObjectMetadata;
use server_domain::ports::objects::ObjectError;
use server_domain::principal::Principal;
use server_domain::record_id::ObjectId;
use tower::ServiceExt;

use super::*;
use crate::auth::{PeerAddress, Scheme};
use crate::proxy::TrustedProxies;
use crate::registry::{Csrf, Registry};

/// A query with a field that may come several times. No route has one at the moment.
#[derive(serde::Serialize, serde::Deserialize, server_api_types::TS)]
#[ts(crate = "server_api_types::ts_rs")]
struct SampleQuery {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<SortOrder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search: Option<String>,
}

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
    MultipartBody<AdminCompanyImageForm>,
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
    QueryInput<SampleQuery>,
    Nothing,
    NoHeaders,
    JsonReply<SampleQuery>,
    public(),
    Csrf::NotApplicable,
    [repeated("tags"), scalar("limit", ParamType::String), scalar("skip", ParamType::String), scalar("order", ParamType::String), scalar("search", ParamType::String)],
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

fn extracted_head(method: &str) -> Option<HeadRequest> {
    let (mut parts, _) = Request::builder()
        .method(method)
        .body(Body::empty())
        .unwrap()
        .into_parts();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(ConditionalHeaders::extract(&mut parts))
        .unwrap()
        .head
}

fn send(
    router: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::from(body.to_owned())).unwrap();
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
                    ObjectReply::NotModified {
                        content_length: 5,
                        headers,
                    }
                } else if let Some(request) = context.headers.head {
                    ObjectReply::Head {
                        request,
                        content_length: 5,
                        headers,
                    }
                } else {
                    ObjectReply::Downloaded(Bytes::from_static(b"image"), headers)
                })
            },
        )
        .unwrap(),
    );
    for (method, conditional, expected, expected_body) in [
        ("GET", false, StatusCode::OK, b"image".as_slice()),
        ("GET", true, StatusCode::NOT_MODIFIED, b"".as_slice()),
        ("HEAD", false, StatusCode::OK, b"".as_slice()),
        ("HEAD", true, StatusCode::NOT_MODIFIED, b"".as_slice()),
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
        if conditional {
            assert!(!headers.contains_key(header::CONTENT_TYPE));
            assert_eq!(headers[header::CONTENT_LENGTH], "5", "{method} 304");
        } else {
            assert_eq!(headers[header::CONTENT_TYPE], "image/png");
            assert_eq!(headers[header::CONTENT_LENGTH], "5");
        }
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=60");
        assert_eq!(bytes, expected_body);
    }
}

#[test]
fn multipart_handler_receives_bounded_bytes_and_boundary() {
    let state = state();
    let router =
        router(
            bind::<Upload>(
                state.clone(),
                |context: Context<Upload>,
                 _: String,
                 (),
                 form: Multipart<AdminCompanyImageForm>| async move {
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
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/fixture/item",
            &[("content-type", "application/x-www-form-urlencoded")],
            &format!("logout_token={}", "x".repeat(128)),
        )
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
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
            |_context: Context<Query>, _: String, query: SampleQuery, ()| async move {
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
                assert_eq!(id.as_str(), "00000000-0000-0000-0000-000000000000");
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

#[test]
fn form_bytes_preserve_delimiters_spaces_and_long_values() {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let long = "a".repeat(70_000);
            for (encoded, expected) in [
                ("a#b".to_owned(), "a#b".to_owned()),
                ("a+b".to_owned(), "a b".to_owned()),
                ("a%20b".to_owned(), "a b".to_owned()),
                ("a b".to_owned(), "a b".to_owned()),
                ("%23%2B%26%3D%C3%A9".to_owned(), "#+&=é".to_owned()),
                ("%".to_owned(), "%".to_owned()),
                ("%2".to_owned(), "%2".to_owned()),
                ("%GG".to_owned(), "%GG".to_owned()),
                ("%2G%41".to_owned(), "%2GA".to_owned()),
                ("%%41+%2B".to_owned(), "%A +".to_owned()),
                (long.clone(), long),
            ] {
                let request = Request::builder()
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("logout_token={encoded}")))
                    .unwrap();
                let form = FormBody::<OidcLogoutForm>::extract(request).await.unwrap();
                assert_eq!(form.logout_token, expected);
            }
        });
}

#[test]
fn malformed_form_bytes_are_bad_requests() {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            for bytes in [
                b"logout_token=%FF".as_slice(),
                b"logout_token=%C3%28".as_slice(),
                b"logout_token=\xff".as_slice(),
                b"%FF=value".as_slice(),
                b"logout_token=a&logout_token=b".as_slice(),
            ] {
                let request = Request::builder()
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(bytes))
                    .unwrap();
                let error = FormBody::<OidcLogoutForm>::extract(request)
                    .await
                    .unwrap_err();
                assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
            }
        });
}

#[test]
fn object_encoder_sets_security_headers_on_every_variant() {
    let origin = ExternalOrigin::new(Scheme::Https, "example.test", None).unwrap();
    for variant in 0..3 {
        let headers = ObjectHeaders {
            content_type: HeaderValue::from_static("image/png"),
            etag: HeaderValue::from_static("hash"),
            cache_control: HeaderValue::from_static("private, max-age=60"),
        };
        let reply = match variant {
            0 => ObjectReply::Downloaded(Bytes::from_static(b"image"), headers),
            1 => ObjectReply::Head {
                request: extracted_head("HEAD").unwrap(),
                content_length: 70_000,
                headers,
            },
            _ => ObjectReply::NotModified {
                content_length: 70_000,
                headers,
            },
        };
        let response = reply.encode(&origin).unwrap();
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(response.headers()[header::ETAG], "hash");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, max-age=60"
        );
        if variant == 2 {
            assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
            assert!(!response.headers().contains_key(header::CONTENT_TYPE));
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "70000");
        } else {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        }
        if variant == 1 {
            assert_eq!(response.headers()[header::CONTENT_LENGTH], "70000");
        }
    }
}

/// Has some parts and counts how many were asked for. Without an end it fails after the second.
struct Parts {
    metadata: ObjectMetadata,
    left: u32,
    ends: bool,
    reads: Arc<AtomicUsize>,
}

impl ObjectContent for Parts {
    fn metadata(&self) -> &ObjectMetadata {
        &self.metadata
    }

    fn next(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, ObjectError>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let answer = match self.left.checked_sub(1) {
            Some(left) => {
                self.left = left;
                Ok(Some(b"part".to_vec()))
            }
            None if self.ends => Ok(None),
            None => Err(ObjectError::Storage),
        };
        Box::pin(async { answer })
    }
}

#[test]
fn an_object_is_read_no_faster_than_it_is_sent() {
    let origin = ExternalOrigin::new(Scheme::Https, "example.test", None).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for ends in [true, false] {
        let reads = Arc::new(AtomicUsize::new(0));
        let content = Parts {
            metadata: ObjectMetadata {
                id: ObjectId::parse("50000000-0000-0000-0000-000000000001").unwrap(),
                sha256: [7; 32],
                size: 12,
                media_type: "image/png".into(),
                purpose: ObjectPurpose::GameImage,
                visibility: ObjectVisibility::Users,
                owner: None,
                created_at: 0,
            },
            left: if ends { 3 } else { 2 },
            ends,
            reads: Arc::clone(&reads),
        };
        let headers = ObjectHeaders {
            content_type: HeaderValue::from_static("image/png"),
            etag: HeaderValue::from_static("hash"),
            cache_control: HeaderValue::from_static("private, no-cache"),
        };
        let reply = ObjectReply::Streamed(Box::new(content), headers);
        let response = reply.encode(&origin).unwrap();
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "12");
        let mut parts = response.into_body().into_data_stream();
        let sent = if ends { 3 } else { 2 };
        for read in 0..sent {
            assert_eq!(reads.load(Ordering::SeqCst), read);
            let part = runtime.block_on(parts.next()).unwrap();
            assert_eq!(part.unwrap(), "part");
        }
        if !ends {
            assert!(runtime.block_on(parts.next()).unwrap().is_err());
        }
        assert!(runtime.block_on(parts.next()).is_none());
        assert_eq!(reads.load(Ordering::SeqCst), sent + 1);
    }
}

#[test]
fn repeated_empty_values_are_decoded_by_the_query_codec() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Lists {
        #[serde(default)]
        values: Vec<String>,
    }

    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            for (query, expected) in [
                ("", vec![]),
                ("values=", vec![]),
                ("values=x", vec!["x"]),
                ("values=&values=x&values=", vec!["", "x", ""]),
                ("values=a%2Cb&values=c+d", vec!["a,b", "c d"]),
            ] {
                let (mut parts, _) = Request::builder()
                    .uri(format!("/?{query}"))
                    .body(Body::empty())
                    .unwrap()
                    .into_parts();
                let value = ApiQuery::<Lists>::from_request_parts(&mut parts, &())
                    .await
                    .unwrap();
                assert_eq!(value.0.values, expected);
            }
        });
}

#[test]
fn uuid_constructor_validates_and_preserves_spelling() {
    let value = "01234567-89AB-cdef-0123-456789abcdef";
    assert_eq!(Uuid::new(value.to_owned()).unwrap().as_str(), value);
    for value in [
        "",
        "0123456789abcdef0123456789abcdef",
        "g1234567-89ab-cdef-0123-456789abcdef",
    ] {
        assert!(Uuid::new(value.to_owned()).is_err());
    }
}

#[test]
fn undeclared_shape_roots_fail_route_validation_without_panicking() {
    let contract = Contract::new(
        ResponseKind::Json,
        &[200],
        Limits::new(0, Duration::from_secs(1)),
    )
    .response_shape::<(String, bool)>();
    assert!(matches!(
        Route::new(
            Method::Get,
            "/invalid-shape",
            public(),
            contract,
            || async { "ok" }
        ),
        Err(RegistryError::InvalidShape(_))
    ));
}

#[test]
fn head_reply_requires_a_token_from_a_head_request() {
    assert!(extracted_head("GET").is_none());
    assert!(extracted_head("POST").is_none());
    assert!(extracted_head("HEAD").is_some());
}

#[test]
fn codec_categories_have_separate_seals() {
    // Inference is ambiguous if the type ever gains this category's seal.
    macro_rules! not_sealed {
        ($ty:ty, $bound:path) => {{
            trait Unambiguous<A> {
                fn check() {}
            }
            impl<T: ?Sized> Unambiguous<()> for T {}
            impl<T: ?Sized + $bound> Unambiguous<u8> for T {}
            let _ = <$ty as Unambiguous<_>>::check;
        }};
    }

    not_sealed!(String, sealed::Reply);
    not_sealed!(String, sealed::Body);
    not_sealed!(String, sealed::Parts);
    not_sealed!(Nothing, sealed::Reply);
    not_sealed!(Nothing, sealed::Path);
    not_sealed!(JsonReply<EmptyObject>, sealed::Parts);
    not_sealed!(JsonReply<EmptyObject>, sealed::Body);
    not_sealed!(JsonReply<EmptyObject>, sealed::Path);
    not_sealed!(JsonBody<EmptyObject>, sealed::Reply);
    not_sealed!(JsonBody<EmptyObject>, sealed::Parts);
    not_sealed!(QueryInput<EmptyObject>, sealed::Reply);
    not_sealed!(QueryInput<EmptyObject>, sealed::Body);
}

#[test]
fn only_the_oidc_callback_uses_an_opaque_query() {
    let routes: Vec<_> = crate::registry::application()
        .inventory()
        .into_iter()
        .filter(|route| route.contract.has_raw_query())
        .map(|route| (route.method, route.path))
        .collect();
    assert_eq!(routes, vec![("GET", "/auth/callback/oidc".to_owned())]);
}

#[test]
fn query_codecs_are_preserved_and_inconsistent_pairs_are_rejected() {
    use crate::registry::QueryCodec;

    fixture!(
        ScalarArray,
        Get,
        PathInput<String, Id>,
        QueryInput<SampleQuery>,
        Nothing,
        NoHeaders,
        NoContent,
        public(),
        Csrf::NotApplicable,
        [scalar("tags", ParamType::StringArray)],
    );
    let contract = endpoint_contract::<ScalarArray>();
    assert_eq!(contract.query_params()[0].codec, QueryCodec::Scalar);
    assert!(matches!(
        placeholder::<ScalarArray>(),
        Err(RegistryError::InvalidQueryCodec(_))
    ));

    for kind in [
        ParamType::String,
        ParamType::Integer,
        ParamType::Uuid,
        ParamType::Boolean,
        ParamType::StringArray,
    ] {
        for codec in [QueryCodec::Scalar, QueryCodec::RepeatedKey, QueryCodec::Csv] {
            let contract = Contract::new(
                ResponseKind::Empty,
                &[204],
                Limits::new(0, Duration::from_secs(1)),
            )
            .query_field(ParamSpec {
                name: "q",
                kind,
                codec,
            });
            let result = Route::new(Method::Get, "/query", public(), contract, || async {
                StatusCode::NO_CONTENT
            });
            let valid = match codec {
                QueryCodec::Scalar => kind != ParamType::StringArray,
                QueryCodec::RepeatedKey => kind == ParamType::StringArray,
                QueryCodec::Csv => kind == ParamType::String,
            };
            if valid {
                assert!(result.is_ok(), "{kind:?} {codec:?}");
            } else {
                assert!(matches!(result, Err(RegistryError::InvalidQueryCodec(_))));
            }
        }
    }
    let contract = Contract::new(
        ResponseKind::Empty,
        &[204],
        Limits::new(0, Duration::from_secs(1)),
    )
    .raw_query()
    .query_param("q", ParamType::String);
    assert!(matches!(
        Route::new(Method::Get, "/query", public(), contract, || async {
            StatusCode::NO_CONTENT
        }),
        Err(RegistryError::InvalidQueryCodec(_))
    ));
}

#[test]
fn every_query_contract_declares_exactly_its_serde_field_names() {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use serde::de::{IntoDeserializer, value};
    use server_api_types::contracts::{
        admin_import, admin_library, admin_system, admin_tasks, auth, collection, pairing, store,
    };

    #[derive(Default)]
    struct Fields {
        names: Vec<&'static str>,
        sequences: Rc<RefCell<BTreeSet<&'static str>>>,
    }

    struct Field {
        name: &'static str,
        sequences: Rc<RefCell<BTreeSet<&'static str>>>,
    }

    impl<'de> IntoDeserializer<'de, value::Error> for Field {
        type Deserializer = Self;

        fn into_deserializer(self) -> Self {
            self
        }
    }

    impl<'de> serde::Deserializer<'de> for Field {
        type Error = value::Error;

        fn deserialize_any<V: serde::de::Visitor<'de>>(
            self,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            visitor.visit_string(String::new())
        }

        fn deserialize_option<V: serde::de::Visitor<'de>>(
            self,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            visitor.visit_some(self)
        }

        fn deserialize_seq<V: serde::de::Visitor<'de>>(
            self,
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            self.sequences.borrow_mut().insert(self.name);
            visitor.visit_seq(value::SeqDeserializer::<_, value::Error>::new(
                std::iter::empty::<String>(),
            ))
        }

        fn deserialize_enum<V: serde::de::Visitor<'de>>(
            self,
            name: &'static str,
            variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            serde::Deserializer::deserialize_enum(
                value::StringDeserializer::<value::Error>::new(variants[0].to_owned()),
                name,
                variants,
                visitor,
            )
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
            string bytes byte_buf unit unit_struct newtype_struct
            tuple tuple_struct map struct identifier ignored_any
        }
    }

    impl<'de> serde::Deserializer<'de> for &mut Fields {
        type Error = serde::de::value::Error;

        fn deserialize_any<V: serde::de::Visitor<'de>>(
            self,
            _visitor: V,
        ) -> Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("expected a query struct"))
        }

        fn deserialize_struct<V: serde::de::Visitor<'de>>(
            self,
            _name: &'static str,
            fields: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Self::Error> {
            self.names.extend_from_slice(fields);
            visitor.visit_map(value::MapDeserializer::<_, value::Error>::new(
                fields.iter().map(|&name| {
                    (
                        name,
                        Field {
                            name,
                            sequences: self.sequences.clone(),
                        },
                    )
                }),
            ))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
            string bytes byte_buf option unit unit_struct newtype_struct seq
            tuple tuple_struct map enum identifier ignored_any
        }
    }

    fn fields<T: DeserializeOwned>() -> Fields {
        let mut fields = Fields::default();
        let _ = T::deserialize(&mut fields).unwrap();
        assert!(!fields.names.is_empty());
        fields
    }

    let mut seen = std::collections::BTreeSet::new();
    for route in crate::registry::application().inventory() {
        let Some(shape) = route.contract.query_shape_name() else {
            assert!(route.contract.query_params().is_empty());
            continue;
        };
        let mut expected = match shape {
            "NewsQuery" => fields::<NewsQuery>(),
            "CollectionQuery" => fields::<collection::CollectionQuery>(),
            "GameListQuery" => fields::<store::GameListQuery>(),
            "OidcCallbackQuery" => fields::<auth::OidcCallbackQuery>(),
            "PairingClientId" => fields::<pairing::PairingClientId>(),
            "PairingCodeQuery" => fields::<pairing::PairingCodeQuery>(),
            "AdminGameSearchQuery" => fields::<admin_system::AdminGameSearchQuery>(),
            "AdminLibraryQuery" => fields::<admin_library::AdminLibraryQuery>(),
            "AdminImportSearchQuery" => fields::<admin_import::AdminImportSearchQuery>(),
            "AdminImportVersionQuery" => fields::<admin_import::AdminImportVersionQuery>(),
            "AdminVersionPreloadQuery" => fields::<admin_import::AdminVersionPreloadQuery>(),
            "AdminTaskQuery" => fields::<admin_tasks::AdminTaskQuery>(),
            shape => panic!("query field coverage missing for {shape}"),
        };
        let mut declared: Vec<_> = route
            .contract
            .query_params()
            .iter()
            .map(|field| field.name)
            .collect();
        expected.names.sort_unstable();
        declared.sort_unstable();
        assert_eq!(declared, expected.names, "{} {}", route.method, route.path);
        let sequences = expected.sequences.borrow();
        for field in route.contract.query_params() {
            assert_eq!(
                field.codec == crate::registry::QueryCodec::RepeatedKey,
                sequences.contains(field.name),
                "{} {} {}",
                route.method,
                route.path,
                field.name
            );
        }
        seen.insert(shape.to_owned());
    }
    assert_eq!(seen.len(), 12);
}
