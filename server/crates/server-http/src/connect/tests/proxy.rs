// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use super::{Probe, application, network, registry, run};

#[derive(Clone, Copy)]
enum ProxyKind {
    Caddy,
    Nginx,
}

impl ProxyKind {
    fn binary(self) -> &'static str {
        match self {
            Self::Caddy => "caddy",
            Self::Nginx => "nginx",
        }
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Proxy {
    address: SocketAddr,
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
    fn start(kind: ProxyKind, binaries: &Path, upstream: SocketAddr) -> Self {
        let name = kind.binary();
        let directory = Directory(std::env::temp_dir().join(format!(
            "impluvium-server-http-{}-{name}",
            std::process::id(),
        )));
        fs::create_dir(&directory.0).unwrap();
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = reservation.local_addr().unwrap();
        let mut command = Command::new(binaries.join(name));
        match kind {
            ProxyKind::Caddy => caddy(&mut command, &directory.0, address, upstream),
            ProxyKind::Nginx => nginx(&mut command, &directory.0, address, upstream),
        }
        command.stdout(Stdio::null()).stderr(Stdio::inherit());
        drop(reservation);
        let mut proxy = Self {
            address,
            child: command.spawn().unwrap(),
            _directory: directory,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(proxy.child.try_wait().unwrap().is_none(), "{name} exited");
            if TcpStream::connect_timeout(&address, Duration::from_millis(10)).is_ok() {
                return proxy;
            }
            assert!(Instant::now() < deadline, "{name} readiness timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn caddy(command: &mut Command, directory: &Path, address: SocketAddr, upstream: SocketAddr) {
    let routes: Vec<_> = registry::application()
        .connect_inventory()
        .iter()
        .map(|route| {
            serde_json::json!({
                "match": [{"path": [route.path]}],
                "handle": [
                    {"handler": "request_body", "max_size": route.limit.request_bytes},
                    {"handler": "reverse_proxy",
                     "response_buffers": route.limit.response_bytes,
                     "upstreams": [{"dial": upstream.to_string()}],
                     "transport": {"protocol": "http", "versions": ["1.1"], "compression": false}}
                ],
                "terminal": true
            })
        })
        .collect();
    let config = serde_json::json!({
        "admin": {"disabled": true},
        "apps": {"http": {"servers": {"server": {
            "listen": [address.to_string()],
            "automatic_https": {"disable": true},
            "protocols": ["h1", "h2c"],
            "routes": routes
        }}}}
    });
    let file = directory.join("config.json");
    fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
    command
        .env("XDG_CONFIG_HOME", directory.join("config"))
        .env("XDG_DATA_HOME", directory.join("data"))
        .args(["run", "--config"])
        .arg(file);
}

fn nginx(command: &mut Command, directory: &Path, address: SocketAddr, upstream: SocketAddr) {
    let docs = include_str!("../../../../../../docs/admin/reverse-proxy.md");
    let (_, example) = docs.split_once("```nginx\n").unwrap();
    let (example, _) = example.split_once("```").unwrap();
    let location = example
        .replace("192.0.2.10:8080", &upstream.to_string())
        .replace(
            "/var/cache/nginx/connect-client",
            directory.join("body").to_str().unwrap(),
        )
        .replace(
            "/var/cache/nginx/connect-upstream",
            directory.join("proxy").to_str().unwrap(),
        );
    let config = format!(
        "daemon off; master_process off; pid {dir}/nginx.pid; error_log stderr;\n\
         events {{ worker_connections 128; }} http {{ access_log off;\n\
         server {{ listen {address}; http2 on;\n{location}\n}} }}\n",
        dir = directory.display(),
    );
    let file = directory.join("nginx.conf");
    fs::write(&file, config).unwrap();
    command
        .args(["-e", "stderr", "-p"])
        .arg(directory)
        .arg("-c")
        .arg(file);
}

#[test]
#[ignore = "requires the pinned reverse proxies in IMPLUVIUM_HTTP_PROXY_BIN_DIR"]
fn reverse_proxy_wire_matrix() {
    let binaries = PathBuf::from(
        std::env::var_os("IMPLUVIUM_HTTP_PROXY_BIN_DIR")
            .expect("set IMPLUVIUM_HTTP_PROXY_BIN_DIR to the pinned proxy binaries"),
    );
    assert!(binaries.is_absolute());
    run(async {
        for kind in [ProxyKind::Caddy, ProxyKind::Nginx] {
            let probe = std::sync::Arc::new(Probe::default());
            let upstream = network::Running::start(application(&probe)).await;
            let proxy = Proxy::start(kind, &binaries, upstream.address);
            network::matrix(proxy.address, &probe, true).await;
            let before = probe.counts();
            upstream.stop().await;
            network::unavailable(proxy.address).await;
            assert_eq!(probe.counts(), before);
        }
    });
}
