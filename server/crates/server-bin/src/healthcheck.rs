// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A local readiness request with one deadline for connecting, writing and reading.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::ExitCode;
use std::time::Duration;

use tokio::net::TcpStream;

use crate::config::{self, Source};

const DEADLINE: Duration = Duration::from_secs(2);
const MAX_HEADER_BYTES: usize = 8192;

/// Wildcard listeners are reached over loopback in the same address family.
fn target(mut listen: SocketAddr) -> SocketAddr {
    if listen.ip().is_unspecified() {
        listen.set_ip(match listen.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        });
    }
    listen
}

pub(crate) fn run() -> ExitCode {
    match execute(&Source::from_process()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("impluvium-server healthcheck: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn execute(source: &Source) -> Result<(), String> {
    let address = config::listen_address(source).map_err(|error| error.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "could not start the healthcheck runtime".to_owned())?;
    runtime.block_on(probe(target(address), DEADLINE))
}

async fn probe(address: SocketAddr, deadline: Duration) -> Result<(), String> {
    tokio::time::timeout(deadline, request(address))
        .await
        .map_err(|_| "readiness request exceeded its total deadline".to_owned())?
}

async fn request(address: SocketAddr) -> Result<(), String> {
    let stream = TcpStream::connect(address)
        .await
        .map_err(|error| format!("cannot connect to {address}: {}", error.kind()))?;
    let request =
        format!("GET /api/health/ready HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    let mut pending = request.as_bytes();
    while !pending.is_empty() {
        stream
            .writable()
            .await
            .map_err(|_| "cannot write the readiness request".to_owned())?;
        match stream.try_write(pending) {
            Ok(0) => return Err("connection closed while writing the readiness request".to_owned()),
            Ok(count) => pending = &pending[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return Err("cannot write the readiness request".to_owned()),
        }
    }

    let mut headers = [0; MAX_HEADER_BYTES];
    let mut used = 0;
    let mut start = 0;
    let mut scan = 0;
    loop {
        stream
            .readable()
            .await
            .map_err(|_| "cannot read the readiness response".to_owned())?;
        match stream.try_read(&mut headers[used..]) {
            Ok(0) => {
                return Err("connection closed before the readiness headers arrived".to_owned());
            }
            Ok(count) => used += count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return Err("cannot read the readiness response".to_owned()),
        }
        while let Some(offset) = headers[scan..used]
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
        {
            let end = scan + offset + 4;
            let status = response_status(&headers[start..end])
                .ok_or_else(|| "invalid HTTP readiness response".to_owned())?;
            // Switching protocols ends the HTTP exchange. Other 1xx responses precede the final one.
            if status >= 200 || status == 101 {
                return check_status(status);
            }
            start = end;
            scan = end;
        }
        if used == headers.len() {
            return Err("readiness response headers exceed 8192 bytes".to_owned());
        }
        scan = start.max(used.saturating_sub(3));
    }
}

fn is_http_token(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(byte))
}

/// Validate the syntax and framing fields of one complete HTTP/1.x response head.
fn response_status(head: &[u8]) -> Option<u16> {
    let text_byte = |byte: &u8| matches!(*byte, b'\t' | b' '..=b'~' | 0x80..=0xff);
    let mut lines = head.split_inclusive(|&byte| byte == b'\n');
    let mut words = lines
        .next()?
        .strip_suffix(b"\r\n")?
        .splitn(3, |&byte| byte == b' ');
    let version = words.next()?;
    if !matches!(version, b"HTTP/1.0" | b"HTTP/1.1") {
        return None;
    }
    let code = words.next()?;
    if code.len() != 3
        || !code.iter().all(u8::is_ascii_digit)
        || !words.next()?.iter().all(text_byte)
    {
        return None;
    }
    let status: u16 = std::str::from_utf8(code).ok()?.parse().ok()?;
    if !(100..=599).contains(&status) {
        return None;
    }
    let allows_framing = status >= 200 && status != 204;
    let mut content_length = false;
    let mut transfer_encoding = false;
    for line in lines {
        let field = line.strip_suffix(b"\r\n")?;
        if field.is_empty() {
            return Some(status);
        }
        let colon = field.iter().position(|&byte| byte == b':')?;
        let (name, value) = field.split_at(colon);
        let value = &value[1..];
        if !is_http_token(name) || !value.iter().all(text_byte) {
            return None;
        }
        if name.eq_ignore_ascii_case(b"content-length") {
            let length = value.trim_ascii();
            // Require one decimal value rather than normalising duplicate lengths or lists.
            if !allows_framing
                || content_length
                || transfer_encoding
                || !length.iter().all(u8::is_ascii_digit)
                || std::str::from_utf8(length).ok()?.parse::<u64>().is_err()
            {
                return None;
            }
            content_length = true;
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            let mut codings = value.split(|&byte| byte == b',');
            if !allows_framing
                || version == b"HTTP/1.0"
                || content_length
                || !codings.all(|coding| is_http_token(coding.trim_ascii()))
            {
                return None;
            }
            transfer_encoding = true;
        }
    }
    None
}

fn check_status(status: u16) -> Result<(), String> {
    if status == 200 {
        Ok(())
    } else {
        Err(format!(
            "readiness endpoint returned HTTP {status}; expected HTTP 200"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn wildcard_targets_use_loopback_and_preserve_the_port() {
        for ip in [
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ] {
            let mapped = target(SocketAddr::new(ip, 9123));
            assert!(mapped.ip().is_loopback());
            assert_eq!(mapped.is_ipv4(), ip.is_ipv4());
            assert_eq!(mapped.port(), 9123);
        }
        for text in ["192.0.2.10:9124", "[2001:db8::10]:9125"] {
            let address = text.parse().unwrap();
            assert_eq!(target(address), address);
        }
    }

    #[test]
    fn the_listener_uses_the_configuration_field_without_reading_secrets() {
        let default = config::listen_address(&Source::from_pairs(&[])).unwrap();
        assert_eq!(default, SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 8080));
        for text in ["192.0.2.10:9124", "[2001:db8::10]:9125"] {
            let source = Source::from_pairs(&[
                ("IMPLUVIUM_LISTEN", text),
                ("DATABASE_URL_FILE", "/nonexistent-impluvium-secret"),
            ]);
            assert_eq!(
                config::listen_address(&source).unwrap(),
                text.parse::<SocketAddr>().unwrap()
            );
        }
    }

    #[test]
    fn invalid_listener_settings_fail_without_repeating_the_value() {
        for text in ["invalid-listen-marker", "192.0.2.10:0", "localhost:8080"] {
            let reason = execute(&Source::from_pairs(&[("IMPLUVIUM_LISTEN", text)])).unwrap_err();
            assert!(reason.starts_with("IMPLUVIUM_LISTEN:"), "{reason}");
            assert!(!reason.contains(text), "{reason}");
            assert_eq!(reason.lines().count(), 1);
        }
    }

    #[test]
    fn only_http_200_is_accepted() {
        for version in ["HTTP/1.0", "HTTP/1.1"] {
            let head = format!("{version} 200 OK\r\nX-Header: value\r\n\r\n");
            assert!(check_status(response_status(head.as_bytes()).unwrap()).is_ok());
        }
        for line in [
            "HTTP/1.1 503 Unavailable",
            "HTTP/1.1 204 No Content",
            "HTTP/1.1 302 Found",
        ] {
            let head = format!("{line}\r\n\r\n");
            let status = response_status(head.as_bytes()).unwrap();
            assert!(check_status(status).is_err());
        }
        for line in [
            "HTTP/2 200 OK",
            "HTTP/1.1 2000 OK",
            "HTTP/1.1 20 OK",
            "HTTP/1.1 099 Bad status",
            "HTTP/1.1 200",
            "HTTP/1.1 200 OK\r\nBad Name: value",
            "HTTP/1.1 200 OK\r\nHeader : value",
            "HTTP/1.1 200 OK\r\nHeader: val\x00ue",
            "HTTP/1.1 200 OK\r\nHeader: value\nNext: value",
            "not HTTP",
        ] {
            assert_eq!(response_status(format!("{line}\r\n\r\n").as_bytes()), None);
        }
    }

    #[test]
    fn oversized_and_incomplete_headers_are_refused() {
        runtime().block_on(async {
            let hint = b"HTTP/1.1 103 Early Hints\r\n\r\n";
            let mut hints = hint.repeat(MAX_HEADER_BYTES.div_ceil(hint.len()));
            hints.truncate(MAX_HEADER_BYTES);
            for (response, expected) in [
                (
                    vec![b'x'; MAX_HEADER_BYTES],
                    "readiness response headers exceed 8192 bytes",
                ),
                (hints, "readiness response headers exceed 8192 bytes"),
                (
                    b"HTTP/1.1 200 OK\r\n".to_vec(),
                    "connection closed before the readiness headers arrived",
                ),
            ] {
                let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                    .await
                    .unwrap();
                let address = listener.local_addr().unwrap();
                let peer = tokio::spawn(async move {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut request = [0; 1024];
                    let mut used = 0;
                    while !request[..used].windows(4).any(|part| part == b"\r\n\r\n") {
                        stream.readable().await.unwrap();
                        match stream.try_read(&mut request[used..]) {
                            Ok(0) => panic!("the request ended before its headers"),
                            Ok(count) => used += count,
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                            Err(error) => panic!("{error}"),
                        }
                    }
                    let mut pending = response.as_slice();
                    while !pending.is_empty() {
                        stream.writable().await.unwrap();
                        match stream.try_write(pending) {
                            Ok(count) => pending = &pending[count..],
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                            Err(error) => panic!("{error}"),
                        }
                    }
                });
                assert_eq!(probe(address, DEADLINE).await.unwrap_err(), expected);
                peer.await.unwrap();
            }
        });
    }

    #[test]
    fn a_slow_header_does_not_extend_the_total_deadline() {
        runtime().block_on(async {
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let address = listener.local_addr().unwrap();
            let peer = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                loop {
                    stream.writable().await.unwrap();
                    if stream.try_write(b"x").is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            });
            let result = probe(address, Duration::from_millis(50)).await;
            peer.abort();
            assert_eq!(
                result.unwrap_err(),
                "readiness request exceeded its total deadline"
            );
        });
    }
}
