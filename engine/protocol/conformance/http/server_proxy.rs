// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

// This fixture has no dependency on either the client or its TLS harness.
// The server guard tests use cleartext HTTP; the client matrix covers TLS ALPN.
use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct Proxy {
    pub addr: SocketAddr,
    child: Child,
    directory: PathBuf,
}
impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.directory);
    }
}
impl Proxy {
    pub fn start(name: &str, upstream: SocketAddr) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "impluvium-server-proxy-{}-{name}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = reservation.local_addr().unwrap();
        let binaries = std::env::var_os("IMPLUVIUM_HTTP_PROXY_BIN_DIR")
            .expect("proxy binary directory is required");
        let mut command = Command::new(PathBuf::from(binaries).join(name));
        if name == "caddy" {
            let config = serde_json::json!({ "admin": { "disabled": true }, "apps": { "http": { "servers": {
                "contract": { "listen": [addr.to_string()], "automatic_https": { "disable": true },
                    "protocols": ["h1", "h2c"],
                    // See proxies.rs: keeps a fast reply from truncating itself.
                    "enable_full_duplex": true,
                    "routes": [{ "handle": [{ "handler": "reverse_proxy", "flush_interval": -1,
                        "upstreams": [{ "dial": upstream.to_string() }],
                        "transport": { "protocol": "http", "versions": ["1.1"] }
                    }] }] }
            } } } });
            fs::write(
                directory.join("config.json"),
                serde_json::to_vec(&config).unwrap(),
            )
            .unwrap();
            command
                .env("XDG_CONFIG_HOME", directory.join("config"))
                .env("XDG_DATA_HOME", directory.join("data"));
            command
                .args(["run", "--config"])
                .arg(directory.join("config.json"));
        } else {
            fs::write(
                directory.join("nginx.conf"),
                format!(
                    "daemon off; master_process off; pid {dir}/nginx.pid; error_log stderr;\n\
                 events {{ worker_connections 128; }} http {{ access_log off;\n\
                 client_body_temp_path {dir}/body; proxy_temp_path {dir}/proxy;\n\
                 server {{ listen {addr}; http2 on; client_max_body_size 2m; location / {{\n\
                 proxy_pass http://{upstream}; proxy_http_version 1.1; proxy_buffering off;\n\
                 proxy_request_buffering off; }} }} }}",
                    dir = directory.display()
                ),
            )
            .unwrap();
            command
                .args(["-e", "stderr"])
                .arg("-p")
                .arg(&directory)
                .arg("-c")
                .arg(directory.join("nginx.conf"));
        }
        command.stdout(Stdio::null()).stderr(Stdio::inherit());
        drop(reservation);
        let child = command.spawn().unwrap();
        let mut proxy = Self {
            addr,
            child,
            directory,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                proxy.child.try_wait().unwrap().is_none(),
                "proxy exited before readiness"
            );
            if TcpStream::connect_timeout(&addr, Duration::from_millis(10)).is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "proxy readiness timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        proxy
    }
}
