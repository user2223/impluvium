// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{fmt::Write as _, ops::RangeInclusive};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Response, StatusCode, header};
use impluvium_protocol::{
    api::errors::Code, ids::ManifestId, proto::impluvium::v2::ErrorReason, ticket,
};

use super::{ChunkId, StatusFault};

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const RETRY_AFTER: u8 = 7;

/// Format the authorization header value for a binary ticket envelope.
pub fn bearer_header(ticket: &[u8]) -> String {
    format!("Bearer {}", encode_base64(ticket, BASE64URL))
}

/// A depot v2 route relative to the configured endpoint prefix.
pub fn chunk_path(manifest: ManifestId, chunk: ChunkId) -> String {
    format!("/depot/v2/{}/{}", hex(manifest), hex(chunk))
}

pub(super) fn ticket_bytes(headers: &HeaderMap) -> Option<Vec<u8>> {
    let authorization = headers.get_all(header::AUTHORIZATION);
    let mut values = authorization.iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() || value.len() > ticket::MAX_AUTHORIZATION_BYTES {
        return None;
    }
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let token = token.trim_start_matches(' ');
    if token.is_empty() || token.len() > ticket::MAX_TOKEN_CHARACTERS || token.len() % 4 == 1 {
        return None;
    }

    let mut bytes = Vec::with_capacity(token.len() * 6 / 8);
    let mut buffer = 0u16;
    let mut bits = 0;
    for symbol in token.bytes() {
        let digit = match symbol {
            b'A'..=b'Z' => symbol - b'A',
            b'a'..=b'z' => symbol - b'a' + 26,
            b'0'..=b'9' => symbol - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u16::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
        }
    }
    (buffer & ((1 << bits) - 1) == 0).then_some(bytes)
}

fn encode_base64(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut text = String::new();
    let mut buffer = 0u16;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u16::from(*byte);
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            let digit = usize::from((buffer >> bits) & 63);
            text.extend(alphabet.get(digit).copied().map(char::from));
        }
    }
    if bits > 0 {
        let digit = usize::from((buffer << (6 - bits)) & 63);
        text.extend(alphabet.get(digit).copied().map(char::from));
    }
    text
}

fn hex(id: [u8; 32]) -> String {
    let mut text = String::with_capacity(64);
    for byte in id {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn parse_id(text: &str) -> Option<[u8; 32]> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }

    let mut id = [0; 32];
    if text.len() != id.len() * 2 {
        return None;
    }
    for (byte, &[high, low]) in id.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *byte = digit(high)? << 4 | digit(low)?;
    }
    Some(id)
}

pub(super) fn route_ids(path: &str) -> Option<(ManifestId, ChunkId)> {
    let (manifest, chunk) = path.split_once('/')?;
    Some((parse_id(manifest)?, parse_id(chunk)?))
}

fn decimal(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(text.bytes().fold(0usize, |number, byte| {
        number
            .saturating_mul(10)
            .saturating_add(usize::from(byte - b'0'))
    }))
}

fn byte_range(header: &HeaderValue, size: usize) -> Option<RangeInclusive<usize>> {
    const OWS: [char; 2] = [' ', '\t'];

    let end = size.checked_sub(1)?;
    let (unit, value) = header.to_str().ok()?.trim_matches(OWS).split_once('=')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    // Whitespace around list commas is allowed. The first element starts
    // immediately after "=". An empty list element does not count as a range.
    let mut list = value.split(',');
    let first = list.next()?.trim_end_matches(OWS);
    let mut ranges = std::iter::once(first)
        .chain(list.map(|part| part.trim_matches(OWS)))
        .filter(|part| !part.is_empty());
    let range = ranges.next()?;
    if ranges.next().is_some() {
        return None;
    }

    let (first, last) = range.split_once('-')?;
    if first.is_empty() {
        let count = decimal(last)?;
        return (count > 0).then_some(size.saturating_sub(count)..=end);
    }
    let first = decimal(first)?;
    let last = if last.is_empty() {
        end
    } else {
        decimal(last)?.min(end)
    };
    (first <= last).then_some(first..=last)
}

pub(super) fn chunk_response(
    ranges: &[HeaderValue],
    chunk: ChunkId,
    bytes: &Bytes,
) -> Option<Response<Bytes>> {
    let mut response = match ranges {
        [] => Response::new(bytes.clone()),
        [header] => {
            let range = byte_range(header, bytes.len())?;
            let content_range = format!("bytes {}-{}/{}", range.start(), range.end(), bytes.len());
            let mut response = Response::new(bytes.slice(range));
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::try_from(content_range).ok()?,
            );
            response
        }
        _ => return None,
    };
    let length = response.body().len();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_LENGTH, length.into());
    headers.insert(
        header::ETAG,
        HeaderValue::try_from(format!("\"{}\"", hex(chunk))).ok()?,
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, immutable"),
    );
    Some(response)
}

pub(super) fn invalid_range(size: usize) -> Response<Bytes> {
    let mut response = error(StatusCode::RANGE_NOT_SATISFIABLE, Code::out_of_range, &[]);
    if let Ok(value) = HeaderValue::try_from(format!("bytes */{size}")) {
        response.headers_mut().insert(header::CONTENT_RANGE, value);
    }
    response
}

pub(super) fn not_found() -> Response<Bytes> {
    error(StatusCode::NOT_FOUND, Code::not_found, &[])
}

pub(super) fn method_not_allowed() -> Response<Bytes> {
    let mut response = error(StatusCode::METHOD_NOT_ALLOWED, Code::unimplemented, &[]);
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET"));
    response
}

pub(super) fn unauthorized(expired: bool) -> Response<Bytes> {
    let reason = reason_detail(ErrorReason::TicketExpired);
    let mut response = error(
        StatusCode::UNAUTHORIZED,
        Code::unauthenticated,
        if expired { &reason } else { &[] },
    );
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer error=\"invalid_token\""),
    );
    response
}

pub(super) fn forbidden() -> Response<Bytes> {
    error(
        StatusCode::FORBIDDEN,
        Code::permission_denied,
        &reason_detail(ErrorReason::TicketScope),
    )
}

pub(super) fn status(fault: StatusFault, index: usize) -> Response<Bytes> {
    let mut response = match fault {
        StatusFault::ServerStarting => error(
            StatusCode::SERVICE_UNAVAILABLE,
            Code::unavailable,
            &reason_detail(ErrorReason::ServerStarting),
        ),
        StatusFault::Unauthorized => unauthorized(false),
        StatusFault::Forbidden => forbidden(),
        StatusFault::NotFound => not_found(),
        StatusFault::LibraryChanged => error(
            StatusCode::CONFLICT,
            Code::aborted,
            &reason_detail(ErrorReason::LibraryChanged),
        ),
        StatusFault::RateLimited | StatusFault::RateLimitedUnavailable => {
            let (status, code) = if fault == StatusFault::RateLimited {
                (StatusCode::TOO_MANY_REQUESTS, Code::resource_exhausted)
            } else {
                (StatusCode::SERVICE_UNAVAILABLE, Code::unavailable)
            };
            error(
                status,
                code,
                &[0x08, ErrorReason::RateLimited as u8, 0x18, RETRY_AFTER],
            )
        }
        StatusFault::Internal => {
            // ErrorInfo.metadata contains one entry with a 16-digit request ID.
            let detail = format!("\x12\x1e\x0a\x0arequest_id\x12\x10{index:016x}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                Code::internal,
                detail.as_bytes(),
            )
        }
        StatusFault::InsufficientStorage => error(
            StatusCode::INSUFFICIENT_STORAGE,
            Code::resource_exhausted,
            &[],
        ),
    };
    if matches!(
        fault,
        StatusFault::ServerStarting
            | StatusFault::RateLimited
            | StatusFault::RateLimitedUnavailable
    ) {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, u16::from(RETRY_AFTER).into());
    }
    response
}

pub(super) fn forbidden_redirect() -> Response<Bytes> {
    let mut response = Response::new(Bytes::new());
    *response.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    response
        .headers_mut()
        .insert(header::LOCATION, HeaderValue::from_static("/outside-depot"));
    response
}

fn reason_detail(reason: ErrorReason) -> [u8; 2] {
    // ErrorInfo.reason is field 1. The fixture reasons fit in one varint byte.
    [0x08, reason as u8]
}

fn error(status: StatusCode, code: Code, detail: &[u8]) -> Response<Bytes> {
    let body = if detail.is_empty() {
        format!(r#"{{"code":"{code:?}","message":"depot request rejected"}}"#)
    } else {
        let value = encode_base64(detail, BASE64);
        format!(
            r#"{{"code":"{code:?}","message":"depot request rejected","details":[{{"type":"impluvium.v2.ErrorInfo","value":"{value}"}}]}}"#
        )
    };
    let mut response = Response::new(Bytes::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

pub(super) fn response_head(response: &Response<Bytes>) -> String {
    let mut head = format!("HTTP/1.1 {}\r\nconnection: close\r\n", response.status());
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            let _ = write!(head, "{name}: {value}\r\n");
        }
    }
    head.push_str("\r\n");
    head
}
