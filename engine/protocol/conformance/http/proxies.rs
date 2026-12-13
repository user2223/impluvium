// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    process::{Child, Command, Stdio},
};

use crate::trust::Tls;

use super::{
    network::{DEADLINE, Protocol},
    pki::{Directory, Pki},
};

pub struct Proxy {
    pub url: String,
    pub tls: Tls,
    child: Child,
    _directory: Directory,
}
impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Proxy {
    pub async fn start(name: &str, upstream: SocketAddr, protocol: Protocol) -> Self {
        let directory = Directory::new();
        let dir = &directory.0;
        let pki = Pki::new(false, false, true);
        fs::write(dir.join("chain.pem"), pki.pem_chain()).unwrap();
        fs::write(dir.join("key.pem"), pki.pem_key()).unwrap();
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = reservation.local_addr().unwrap();
        let bin = std::env::var_os("IMPLUVIUM_HTTP_PROXY_BIN_DIR")
            .expect("proxy binary directory is required");
        let mut command = Command::new(std::path::Path::new(&bin).join(name));
        if name == "caddy" {
            // Caddy closes TLS connections before the handshake when h1 is disabled:
            // its preface check hides the TLS connection, and Go's server then skips
            // HTTP/2 and has no HTTP/1. The ALPN policy alone keeps the H2 case on h2.
            let protocols: &[&str] = if matches!(protocol, Protocol::H1) {
                &["h1"]
            } else {
                &["h1", "h2"]
            };
            let config = serde_json::json!({
                "admin": { "disabled": true },
                "apps": {
                    "tls": { "certificates": { "load_files": [{ "certificate": dir.join("chain.pem"), "key": dir.join("key.pem") }] } },
                    "http": { "servers": { "contract": {
                        "listen": [addr.to_string()],
                        "protocols": protocols,
                        "automatic_https": { "disable": true },
                        // Without this, Go closes the HTTP/1 request body once a fast
                        // reply starts, even if the proxy's sender is still reading its
                        // end. The sender then drops the upstream connection, and a
                        // valid reply reaches the client truncated.
                        "enable_full_duplex": true,
                        "tls_connection_policies": [{ "alpn": [if matches!(protocol, Protocol::H1) { "http/1.1" } else { "h2" }] }],
                        "routes": [{ "handle": [{ "handler": "reverse_proxy", "flush_interval": -1,
                            "upstreams": [{ "dial": upstream.to_string() }],
                            "transport": { "protocol": "http", "versions": ["1.1"] }
                        }] }]
                    } } }
                }
            });
            fs::write(
                dir.join("config.json"),
                serde_json::to_vec(&config).unwrap(),
            )
            .unwrap();
            command
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"));
            command
                .args(["run", "--config"])
                .arg(dir.join("config.json"));
        } else {
            let config = format!(
                "daemon off; master_process off; pid {dir}/nginx.pid; error_log stderr;\n\
                 events {{ worker_connections 128; }}\n\
                 http {{ access_log off; client_body_temp_path {dir}/body; proxy_temp_path {dir}/proxy;\n\
                 server {{ listen {addr} ssl; http2 {h2}; ssl_certificate {dir}/chain.pem; ssl_certificate_key {dir}/key.pem;\n\
                 client_max_body_size 2m; location / {{ proxy_pass http://{upstream}; proxy_http_version 1.1;\n\
                 proxy_set_header Connection \"\"; proxy_buffering off; proxy_request_buffering off; }} }} }}\n",
                dir = dir.display(),
                h2 = if matches!(protocol, Protocol::H2) {
                    "on"
                } else {
                    "off"
                },
            );
            fs::write(dir.join("nginx.conf"), config).unwrap();
            command
                .args(["-e", "stderr"])
                .arg("-p")
                .arg(dir)
                .arg("-c")
                .arg(dir.join("nginx.conf"));
        }
        command.stdout(Stdio::null()).stderr(Stdio::inherit());
        drop(reservation);
        let child = command.spawn().expect("start pinned reverse proxy");
        let mut proxy = Self {
            url: format!("https://localhost:{}", addr.port()),
            tls: pki.tls(),
            child,
            _directory: directory,
        };
        let deadline = tokio::time::Instant::now() + DEADLINE;
        loop {
            assert!(
                proxy.child.try_wait().unwrap().is_none(),
                "reverse proxy exited before readiness"
            );
            if tokio::net::TcpStream::connect(addr).await.is_ok() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "reverse proxy readiness timed out"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        proxy
    }
}
