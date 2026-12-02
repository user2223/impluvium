// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use crate::{error::Reason, transport::Method};
use impluvium_protocol::api::Codec;

#[derive(Clone, Copy, Debug)]
pub enum Expected {
    Success,
    Rpc {
        code: connectrpc::ErrorCode,
        unknown_details: usize,
        revoked: bool,
    },
    Rejected(Reason),
}

#[derive(Clone, Debug)]
pub struct Case {
    pub name: &'static str,
    pub method: Method,
    pub status: u16,
    pub content_type: &'static str,
    pub encoding: Option<&'static str>,
    pub location: Option<String>,
    pub body: Vec<u8>,
    pub hold_open: bool,
    pub expected: Expected,
}

pub fn cases(codec: Codec) -> Vec<Case> {
    use Expected::{Rejected, Rpc, Success};
    let json = matches!(codec, Codec::Json);
    let success = |name, method, binary: Vec<u8>, text: Vec<u8>, expected| Case {
        name,
        method,
        status: 200,
        content_type: if json {
            "application/json"
        } else {
            "application/proto"
        },
        encoding: None,
        location: None,
        body: if json { text } else { binary },
        hold_open: false,
        expected,
    };
    let error = |name, status, body: Vec<u8>, expected| Case {
        name,
        method: Method::RevokeSelf,
        status,
        content_type: "application/json",
        encoding: None,
        location: None,
        body,
        hold_open: false,
        expected,
    };
    let mut exact_binary = vec![0xa2, 0x06, 0xfb, 0xff, 0x03];
    exact_binary.resize(65_536, 0);
    let mut exact_json = b"{}".to_vec();
    exact_json.resize(65_536, b' ');
    let mut excessive_binary = exact_binary.clone();
    // Increase the valid unknown field's length by one padding byte.
    excessive_binary[2] += 1;
    excessive_binary.push(0);
    let mut excessive_json = exact_json.clone();
    excessive_json.push(b' ');
    let mut token = vec![0x12, 0x80, 0x08];
    token.extend_from_slice(&[b'a'; 1024]);
    let mut device = Vec::new();
    for (field, value) in [
        (1, "33333333-3333-3333-3333-333333333333"),
        (2, "Device"),
        (3, "linux"),
        (4, "x86_64"),
        (5, "1.0.0"),
    ] {
        device.extend_from_slice(&[field << 3 | 2, value.len() as u8]);
        device.extend_from_slice(value.as_bytes());
    }
    device.extend_from_slice(&[0x32, 0, 0x3a, 0]);
    let mut devices = Vec::new();
    for _ in 0..200 {
        devices.extend_from_slice(&[0x0a, device.len() as u8]);
        devices.extend_from_slice(&device);
    }
    let rpc = |code, unknown_details, revoked| Rpc {
        code,
        unknown_details,
        revoked,
    };
    let mut exact_error = br#"{"code":"unauthenticated"}"#.to_vec();
    exact_error.resize(65_536, b' ');
    let mut excessive_error = exact_error.clone();
    excessive_error.push(b' ');
    let mut rows = vec![
        success("empty-success", Method::RevokeSelf, vec![], b"{}".to_vec(), Success),
        success("exact-byte-limit", Method::RevokeSelf, exact_binary, exact_json, Success),
        success(
            "exact-string-limit",
            Method::ListDevices,
            token,
            format!(r#"{{"nextPageToken":"{}"}}"#, "a".repeat(1024)).into_bytes(),
            Success,
        ),
        success(
            "exact-element-limit",
            Method::ListDevices,
            devices,
            format!(r#"{{"devices":[{}]}}"#, vec![r#"{"deviceId":"33333333-3333-3333-3333-333333333333","name":"Device","platform":"linux","arch":"x86_64","clientVersion":"1.0.0","createdAt":"1970-01-01T00:00:00Z","lastSeenAt":"1970-01-01T00:00:00Z"}"#; 200].join(",")).into_bytes(),
            Success,
        ),
        success(
            "malformed-success",
            Method::ListDevices,
            vec![0],
            b"{".to_vec(),
            Rejected(if json { Reason::invalid_json } else { Reason::malformed_wire }),
        ),
        success(
            "duplicate-singular",
            Method::ListDevices,
            vec![0x12, 0, 0x12, 0],
            br#"{"nextPageToken":"","next_page_token":""}"#.to_vec(),
            Rejected(Reason::duplicate_field),
        ),
        success(
            "split-message",
            Method::GetGame,
            vec![0x0a, 0, 0x0a, 0],
            br#"{"game":{},"game":{}}"#.to_vec(),
            Rejected(if json { Reason::duplicate_json_key } else { Reason::split_message }),
        ),
        success(
            "element-flood",
            Method::ListDevices,
            [0x0a, 0].repeat(201),
            format!(r#"{{"devices":[{}]}}"#, vec!["{}"; 201].join(",")).into_bytes(),
            Rejected(Reason::element_limit_exceeded),
        ),
        success(
            "wrong-field-type",
            Method::ListDevices,
            vec![0x08, 0],
            br#"{"devices":true}"#.to_vec(),
            Rejected(if json { Reason::json_type_mismatch } else { Reason::wrong_wire_type }),
        ),
        success(
            "string-overflow",
            Method::ListDevices,
            {
                let mut bytes = vec![0x12, 0x81, 0x08];
                bytes.extend_from_slice(&[b'a'; 1025]);
                bytes
            },
            format!(r#"{{"nextPageToken":"{}"}}"#, "a".repeat(1025)).into_bytes(),
            Rejected(Reason::byte_limit_exceeded),
        ),
        success(
            "unknown-extension",
            Method::ListDevices,
            vec![0xa0, 0x06, 1],
            br#"{"future":{"option":[1,2]}}"#.to_vec(),
            Success,
        ),
        Case {
            hold_open: true,
            ..success(
                "oversized-body",
                Method::RevokeSelf,
                excessive_binary,
                excessive_json,
                Rejected(Reason::response_too_large),
            )
        },
        error(
            "normal-error",
            401,
            br#"{"code":"unauthenticated","message":"expired","details":[{"type":"impluvium.v2.ErrorInfo","value":"CAU="}]}"#.to_vec(),
            rpc(connectrpc::ErrorCode::Unauthenticated, 0, true),
        ),
        error(
            "unknown-error-code",
            429,
            br#"{"code":"future_code","message":"future"}"#.to_vec(),
            rpc(connectrpc::ErrorCode::Unknown, 0, false),
        ),
        error(
            "duplicate-error-code",
            401,
            br#"{"code":"unknown","code":"unauthenticated"}"#.to_vec(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "detail-flood",
            401,
            format!(
                r#"{{"code":"unauthenticated","details":[{}]}}"#,
                vec![r#"{"type":"future.Detail","value":""}"#; 17].join(",")
            )
            .into_bytes(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "invalid-detail-base64",
            401,
            br#"{"code":"unauthenticated","details":[{"type":"impluvium.v2.ErrorInfo","value":"!"}]}"#.to_vec(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "duplicate-revocation-reason",
            401,
            br#"{"code":"unauthenticated","details":[{"type":"impluvium.v2.ErrorInfo","value":"CAUICA=="}]}"#.to_vec(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "oversized-detail",
            401,
            format!(
                r#"{{"code":"unknown","details":[{{"type":"future.Detail","value":"{}"}}]}}"#,
                "AAAA".repeat(2731)
            )
            .into_bytes(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "exact-error-byte-limit",
            401,
            exact_error,
            rpc(connectrpc::ErrorCode::Unauthenticated, 0, false),
        ),
        Case {
            hold_open: true,
            ..error(
                "oversized-error",
                401,
                excessive_error,
                Rejected(Reason::broken_error_body),
            )
        },
        error(
            "oversized-message",
            401,
            format!(r#"{{"code":"unknown","message":"{}"}}"#, "x".repeat(4097)).into_bytes(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "duplicate-error-info",
            401,
            br#"{"code":"unknown","details":[{"type":"impluvium.v2.ErrorInfo","value":""},{"type":"impluvium.v2.ErrorInfo","value":""}]}"#.to_vec(),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "unknown-detail",
            401,
            br#"{"code":"unauthenticated","details":[{"type":"future.Detail","value":""}]}"#.to_vec(),
            rpc(connectrpc::ErrorCode::Unauthenticated, 1, false),
        ),
        error(
            "exact-detail-count",
            401,
            format!(
                r#"{{"code":"unauthenticated","details":[{},{{"type":"impluvium.v2.ErrorInfo","value":"CAU="}}]}}"#,
                vec![r#"{"type":"future.Detail","value":""}"#; 15].join(",")
            )
            .into_bytes(),
            rpc(connectrpc::ErrorCode::Unauthenticated, 15, true),
        ),
        error(
            "error-metadata-overflow",
            401,
            super::raw::error_metadata(false),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "duplicate-error-metadata",
            401,
            super::raw::error_metadata(true),
            Rejected(Reason::broken_error_body),
        ),
        error(
            "api-redirect",
            302,
            b"{}".to_vec(),
            Rejected(Reason::redirect_not_allowed),
        ),
    ];
    for (name, status, reason) in [
        ("proxy-413", 413, Reason::request_too_large),
        ("proxy-429", 429, Reason::rate_limited),
        ("proxy-502", 502, Reason::server_unavailable),
    ] {
        let mut row = error(
            name,
            status,
            b"<html>unavailable</html>".to_vec(),
            Rejected(reason),
        );
        row.content_type = "text/html";
        rows.push(row);
    }
    for status in [200, 503] {
        let mut row = error(
            "wrong-content-encoding",
            status,
            b"{}".to_vec(),
            Rejected(Reason::unsupported_content_encoding),
        );
        row.encoding = Some("gzip");
        rows.push(row);
    }
    if json {
        rows.push(success(
            "escaped-key",
            Method::ListDevices,
            vec![],
            br#"{"devices":[],"\u0064evices":[]}"#.to_vec(),
            Rejected(Reason::duplicate_json_key),
        ));
        rows.push(success(
            "unknown-subtree-duplicate",
            Method::ListDevices,
            vec![],
            br#"{"future":{"x":1,"\u0078":2}}"#.to_vec(),
            Rejected(Reason::duplicate_json_key),
        ));
        rows.push(success(
            "unknown-subtree-depth",
            Method::ListDevices,
            vec![],
            super::raw::nested_json(),
            Rejected(Reason::nesting_too_deep),
        ));
        rows.extend([
            success(
                "duplicate-null-alias",
                Method::ListDevices,
                vec![],
                br#"{"nextPageToken":null,"next_page_token":null}"#.to_vec(),
                Rejected(Reason::duplicate_field),
            ),
            success(
                "null-list-item",
                Method::ListDevices,
                vec![],
                br#"{"devices":[null]}"#.to_vec(),
                Rejected(Reason::json_type_mismatch),
            ),
            success(
                "unpaired-surrogate",
                Method::ListDevices,
                vec![],
                br#"{"nextPageToken":"\ud800"}"#.to_vec(),
                Rejected(Reason::invalid_json),
            ),
            success(
                "invalid-device-name",
                Method::ListDevices,
                vec![],
                br#"{"devices":[{"deviceId":"33333333-3333-3333-3333-333333333333","name":"bad\u0000name"}]}"#.to_vec(),
                Rejected(Reason::invalid_text),
            ),
            success(
                "wrong-game",
                Method::GetGame,
                vec![],
                br#"{"game":{"gameId":"44444444-4444-4444-4444-444444444444","name":"Game"}}"#.to_vec(),
                Rejected(Reason::response_identity_mismatch),
            ),
        ]);
    } else {
        rows.push(success(
            "invalid-timestamp",
            Method::BeginSession,
            super::raw::INVALID_TIMESTAMP.to_vec(),
            vec![],
            Rejected(Reason::invalid_timestamp),
        ));
        rows.push(success(
            "split-timestamp",
            Method::BeginSession,
            super::raw::SPLIT_TIMESTAMP.to_vec(),
            vec![],
            Rejected(Reason::split_message),
        ));
        rows.push(success(
            "mixed-platform-elements",
            Method::GetGame,
            super::raw::mixed_platform_flood(),
            vec![],
            Rejected(Reason::element_limit_exceeded),
        ));
    }
    rows
}

pub fn discovery_cases() -> [Case; 3] {
    let valid = serde_json::json!({
        "discovery": 1,
        "product": "impluvium",
        "serverName": "Fixture",
        "serverVersion": "test",
        "instanceId": super::ID,
        "sourceUrl": "https://source.invalid/repo",
        "manifestFormats": [3],
        "protocol": { "major": 2, "revision": 1, "minClientRevision": 1 }
    });
    let mut wrong_product = valid.clone();
    wrong_product["product"] = serde_json::json!("other");
    [
        (
            "discovery",
            serde_json::to_vec(&valid).unwrap(),
            Expected::Success,
        ),
        (
            "wrong-discovery-product",
            serde_json::to_vec(&wrong_product).unwrap(),
            Expected::Rejected(Reason::not_an_impluvium_server),
        ),
        (
            "malformed-discovery",
            b"{".to_vec(),
            Expected::Rejected(Reason::invalid_json),
        ),
    ]
    .map(|(name, body, expected)| Case {
        name,
        method: Method::RevokeSelf,
        status: 200,
        content_type: "application/json",
        encoding: None,
        location: None,
        body,
        hold_open: false,
        expected,
    })
}
