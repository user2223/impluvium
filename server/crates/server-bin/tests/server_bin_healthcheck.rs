// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The healthcheck and startup commands exercised through the server executable.

#[cfg(unix)]
#[path = "../src/scratch.rs"]
mod scratch;

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn server_command(subcommand: &str) -> Command {
    // CARGO_BIN_EXE_impluvium-server is set by Cargo for integration tests.
    let mut command = Command::new(env!("CARGO_BIN_EXE_impluvium-server"));
    command.arg(subcommand).env_clear();
    command
}

fn run_command(command: &mut Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!("server command exceeded the test deadline: {output:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn command(listen: &str) -> Output {
    run_command(server_command("healthcheck").env("IMPLUVIUM_LISTEN", listen))
}

fn failure(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let reason = String::from_utf8(output.stderr.clone()).unwrap();
    assert_eq!(reason.lines().count(), 1, "{reason}");
    assert!(
        reason.starts_with("impluvium-server healthcheck: "),
        "{reason}"
    );
    reason
}

/// Keep the connection open after the response: success must not wait for a body or EOF.
fn endpoint(ip: IpAddr, response: &'static [u8], wildcard: bool) -> Output {
    let listener = TcpListener::bind((ip, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, done) = mpsc::channel();
    let peer = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "healthcheck did not connect");
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < 1024);
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        assert_eq!(
            String::from_utf8(request).unwrap(),
            format!(
                "GET /api/health/ready HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            )
        );
        stream.write_all(response).unwrap();
        let _ = done.recv_timeout(Duration::from_secs(5));
    });
    let listen = if wildcard {
        let ip = match ip {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        SocketAddr::new(ip, address.port())
    } else {
        address
    };
    let output = command(&listen.to_string());
    let _ = stop.send(());
    peer.join().unwrap();
    output
}

#[test]
fn http_200_succeeds_on_the_configured_address_and_port() {
    let output = endpoint(
        Ipv4Addr::LOCALHOST.into(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n",
        false,
    );
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

#[test]
fn ipv6_and_wildcard_listeners_use_the_matching_loopback_and_port() {
    for wildcard in [false, true] {
        let output = endpoint(
            Ipv6Addr::LOCALHOST.into(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
            wildcard,
        );
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn http_503_fails_with_the_status_and_ipv4_wildcard_uses_loopback() {
    let output = endpoint(
        Ipv4Addr::LOCALHOST.into(),
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n",
        true,
    );
    assert!(failure(&output).contains("HTTP 503; expected HTTP 200"));
}

#[test]
fn a_malformed_response_header_fails_even_with_a_200_status() {
    let output = endpoint(
        Ipv4Addr::LOCALHOST.into(),
        b"HTTP/1.1 200 OK\r\nbroken-header\r\n\r\n",
        false,
    );
    assert!(failure(&output).contains("invalid HTTP readiness response"));
}

#[test]
fn invalid_response_framing_fails_even_with_a_200_status() {
    let responses: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nContent-Length: invalid\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length:\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: +1\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 18446744073709551616\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1, 2\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\ncontent-length: 1\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\ntransfer-encoding: chunked\r\n\r\n",
    ];
    for &response in responses {
        let output = endpoint(Ipv4Addr::LOCALHOST.into(), response, false);
        assert!(
            failure(&output).contains("invalid HTTP readiness response"),
            "{response:?}: {output:?}"
        );
    }
}

#[test]
fn invalid_transfer_coding_tokens_fail_without_reading_the_body() {
    let responses: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: @\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: ;\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, @\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, , chunked\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chun ked\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, \x80\r\n\r\n",
    ];
    for &response in responses {
        let output = endpoint(Ipv4Addr::LOCALHOST.into(), response, false);
        assert!(
            failure(&output).contains("invalid HTTP readiness response"),
            "{response:?}: {output:?}"
        );
    }
}

#[test]
fn a_chunked_200_response_succeeds_without_reading_the_body() {
    let responses: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, \tx_coding+1 , ChUnKeD\t\r\n\r\n",
    ];
    for &response in responses {
        let output = endpoint(Ipv4Addr::LOCALHOST.into(), response, false);
        assert!(output.status.success(), "{response:?}: {output:?}");
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}

#[test]
fn informational_responses_are_followed_to_the_final_status() {
    let ready = endpoint(
        Ipv4Addr::LOCALHOST.into(),
        b"HTTP/1.1 103 Early Hints\r\nLink: </style.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\n\r\n",
        false,
    );
    assert!(ready.status.success(), "{ready:?}");
    let unready = endpoint(
        Ipv4Addr::LOCALHOST.into(),
        b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 503 Service Unavailable\r\n\r\n",
        false,
    );
    assert!(failure(&unready).contains("HTTP 503; expected HTTP 200"));
}

#[test]
fn a_peer_that_never_responds_hits_the_total_deadline() {
    let output = endpoint(Ipv4Addr::LOCALHOST.into(), b"", false);
    assert!(failure(&output).contains("exceeded its total deadline"));
}

#[test]
fn a_refused_connection_fails_with_the_configured_target() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let output = command(&address.to_string());
    let reason = failure(&output);
    assert!(
        reason.contains(&format!("cannot connect to {address}")),
        "{reason}"
    );
}

#[test]
fn an_invalid_listen_setting_fails_in_one_line() {
    let output = command("invalid-listen-marker\nsecond-line");
    let reason = failure(&output);
    assert!(reason.contains("IMPLUVIUM_LISTEN:"));
    assert!(!reason.contains("invalid-listen-marker"));
}

#[cfg(unix)]
#[test]
fn an_unwritable_data_directory_fails_before_connecting_to_the_database() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let data = scratch::Scratch::new("start-unwritable-data");
    let web = scratch::Scratch::new("start-unwritable-web");
    for name in ["index.html", "loading.css"] {
        fs::write(web.path().join(name), b"").unwrap();
    }
    const EMPTY_FILE_HASH: &str = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
    let manifest = serde_json::json!({
        "version": 1,
        "files": {
            "index.html": { "size": 0, "sha256": EMPTY_FILE_HASH },
            "loading.css": { "size": 0, "sha256": EMPTY_FILE_HASH },
        },
        "scripts": { "index.html": [] },
    });
    fs::write(web.path().join("csp-hashes.json"), manifest.to_string()).unwrap();
    fs::set_permissions(data.path(), fs::Permissions::from_mode(0o500)).unwrap();

    let database = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    database.set_nonblocking(true).unwrap();
    let addr = database.local_addr().unwrap();
    let output = run_command(
        server_command("start")
            .env("IMPLUVIUM_EXTERNAL_URL", "https://impluvium.example")
            .env("IMPLUVIUM_DATA_DIR", data.path())
            .env("IMPLUVIUM_SPA_DIR", web.path())
            .env("IMPLUVIUM_LOG_FORMAT", "json")
            .env("DATABASE_URL", format!("postgres://u:p@{addr}/test")),
    );
    let lock_exists = data.path().join(".impluvium-lock").exists();
    fs::set_permissions(data.path(), fs::Permissions::from_mode(0o700)).unwrap();

    // A connection made before the child exited stays in the accept queue even if closed.
    let error = database
        .accept()
        .expect_err("startup contacted the database");
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!lock_exists);
    let log = String::from_utf8(output.stderr).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    let event: serde_json::Value = serde_json::from_str(&log).unwrap();
    assert_eq!(event["level"], "error");
    assert_eq!(event["data_directory"], data.path().to_str().unwrap());
    let message = event["message"].as_str().unwrap();
    for part in [
        "not writable",
        "effective UID",
        "GID",
        "ownership",
        "DATA mount",
    ] {
        assert!(message.contains(part), "{message}");
    }
}
