// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

use std::{
    fs,
    net::Ipv4Addr,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, IsCa, KeyPair, SanType, date_time_ymd,
};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};

use crate::{
    error::Reason,
    http::Http,
    response::{Binding, Outcome},
    rpc::{Error, Settings},
    transport::BaseUrl,
    trust::{Platform, Tls},
};
use impluvium_protocol::{api::Codec, connect::impluvium::v2::AuthServiceClient};

use super::{
    AGENT, cases, http_client,
    network::{DEADLINE, Framing, Protocol, Server, run},
};

fn pem(label: &str, der: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut result = format!("-----BEGIN {label}-----\n");
    let encoded = super::raw::base64(der);
    for line in encoded.as_bytes().chunks(64) {
        writeln!(result, "{}", std::str::from_utf8(line).unwrap()).unwrap();
    }
    writeln!(result, "-----END {label}-----").unwrap();
    result
}

pub struct Directory(pub PathBuf);
impl Directory {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "impluvium-http-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Pki {
    root: Certificate,
    issuer: Certificate,
    leaf: Certificate,
    key: KeyPair,
}
impl Pki {
    pub fn new(expired: bool, wrong_name: bool, ip: bool) -> Self {
        let ca = |name: &str| {
            let mut params = CertificateParams::new(vec![]).unwrap();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, name);
            params
        };
        let root_key = KeyPair::generate().unwrap();
        let root = ca("Synthetic root").self_signed(&root_key).unwrap();
        let issuer_key = KeyPair::generate().unwrap();
        let issuer = ca("Synthetic intermediate")
            .signed_by(&issuer_key, &root, &root_key)
            .unwrap();
        let name = if wrong_name {
            "wrong.invalid"
        } else {
            "localhost"
        };
        let mut params = CertificateParams::new(vec![name.into()]).unwrap();
        if ip {
            params
                .subject_alt_names
                .push(SanType::IpAddress(Ipv4Addr::LOCALHOST.into()));
        }
        if expired {
            params.not_before = date_time_ymd(2000, 1, 1);
            params.not_after = date_time_ymd(2001, 1, 1);
        }
        let key = KeyPair::generate().unwrap();
        let leaf = params.signed_by(&key, &issuer, &issuer_key).unwrap();
        Self {
            root,
            issuer,
            leaf,
            key,
        }
    }

    pub fn tls(&self) -> Tls {
        Tls::new(Platform::Linux, vec![self.root.der().clone()]).unwrap()
    }

    pub fn pem_chain(&self) -> String {
        pem("CERTIFICATE", self.leaf.der()) + &pem("CERTIFICATE", self.issuer.der())
    }

    pub fn pem_key(&self) -> String {
        pem("PRIVATE KEY", &self.key.serialize_der())
    }

    fn root_pem(&self) -> String {
        pem("CERTIFICATE", self.root.der())
    }

    pub fn server_config(&self, protocol: Protocol) -> Arc<ServerConfig> {
        let key = PrivatePkcs8KeyDer::from(self.key.serialize_der());
        let mut config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![self.leaf.der().clone(), self.issuer.der().clone()],
                key.into(),
            )
            .unwrap();
        config.alpn_protocols = vec![protocol.alpn().to_vec()];
        Arc::new(config)
    }
}

#[test]
fn synthetic_pki_matrix() {
    // Every platform-store case gets a fresh process, before the verifier or
    // its root loader can cache anything. No host certificate store is changed.
    if let Some(path) = std::env::var_os("IMPLUVIUM_DIRECT_TEST_CHILD") {
        pki_child(PathBuf::from(path));
        return;
    }
    for (name, app, system, expired, wrong, ip, chain, expected) in [
        ("app-ca", true, false, false, false, false, true, true),
        ("system-ca", false, true, false, false, false, true, true),
        ("foreign-ca", true, false, false, false, false, true, false),
        ("missing-ca", false, false, false, false, false, true, false),
        (
            "empty-store",
            false,
            false,
            false,
            false,
            false,
            true,
            false,
        ),
        ("expired", true, false, true, false, false, true, false),
        ("wrong-name", true, false, false, true, false, true, false),
        ("ip-san", true, false, false, false, true, true, true),
        (
            "missing-ip-san",
            true,
            false,
            false,
            false,
            false,
            true,
            false,
        ),
        (
            "empty-store-with-app-ca",
            true,
            false,
            false,
            false,
            false,
            true,
            true,
        ),
        (
            "incomplete-chain",
            true,
            false,
            false,
            false,
            false,
            false,
            false,
        ),
        (
            "complete-chain",
            true,
            false,
            false,
            false,
            false,
            true,
            true,
        ),
    ] {
        let dir = Directory::new();
        let pki = Pki::new(expired, wrong, ip);
        fs::create_dir(dir.0.join("empty")).unwrap();
        let app_root = if name == "foreign-ca" {
            Pki::new(false, false, false).root.der().clone()
        } else {
            pki.root.der().clone()
        };
        fs::write(dir.0.join("root.der"), app_root).unwrap();
        fs::write(dir.0.join("leaf.der"), pki.leaf.der()).unwrap();
        fs::write(dir.0.join("issuer.der"), pki.issuer.der()).unwrap();
        fs::write(dir.0.join("key.der"), pki.key.serialize_der()).unwrap();
        let system_pem = if system {
            pki.root_pem()
        } else if name == "missing-ca" || name == "app-ca" {
            Pki::new(false, false, false).root_pem()
        } else {
            String::new()
        };
        fs::write(dir.0.join("system.pem"), system_pem).unwrap();
        let spec = serde_json::json!({
            "name": name, "app": app, "chain": chain, "expected": expected,
            "ip": name == "ip-san" || name == "missing-ip-san"
        });
        fs::write(dir.0.join("case.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "contract::pki::synthetic_pki_matrix",
                "--nocapture",
            ])
            .env("IMPLUVIUM_DIRECT_TEST_CHILD", &dir.0)
            .env("SSL_CERT_FILE", dir.0.join("system.pem"))
            .env("SSL_CERT_DIR", dir.0.join("empty"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{name}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

fn pki_child(dir: PathBuf) {
    let spec: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("case.json")).unwrap()).unwrap();
    let expected = spec["expected"].as_bool().unwrap();
    let cert = |name| CertificateDer::from(fs::read(dir.join(name)).unwrap());
    let roots = if spec["app"] == true {
        vec![cert("root.der")]
    } else {
        vec![]
    };
    let tls = match Tls::new(Platform::Linux, roots) {
        Ok(tls) => {
            assert_ne!(
                spec["name"], "empty-store",
                "an empty store must fail closed"
            );
            tls
        }
        Err(crate::trust::Error::Platform(d)) => {
            assert_eq!(spec["name"], "empty-store");
            assert_eq!(d.reason, Reason::platform_trust_unavailable);
            // Neither stack can be constructed from an unavailable shared TLS
            // configuration. This is an early failure, with no socket opened.
            return;
        }
        Err(error) => panic!("TLS initialization: {error}"),
    };
    let mut chain = vec![cert("leaf.der")];
    if spec["chain"] == true {
        chain.push(cert("issuer.der"));
    }
    let host_for = |addr: std::net::SocketAddr| {
        if spec["ip"] == true {
            addr.ip().to_string()
        } else {
            "localhost".into()
        }
    };
    run(async {
        let cases = cases::cases(Codec::Binary);
        for protocol in [Protocol::H1, Protocol::H2] {
            let key = PrivatePkcs8KeyDer::from(fs::read(dir.join("key.der")).unwrap());
            let mut config = ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(chain.clone(), key.into())
                .unwrap();
            config.alpn_protocols = vec![protocol.alpn().to_vec()];
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let server = Server::start(cases.clone(), protocol, Framing::Length, Some(acceptor));
            let base = BaseUrl::parse(&format!(
                "https://{}:{}/0",
                host_for(server.addr),
                server.addr.port(),
            ))
            .unwrap();
            let settings = Settings::new(base.clone());
            match protocol {
                Protocol::H1 => {
                    let http = Http::new(&tls, AGENT, DEADLINE).unwrap();
                    let transport = http.rpc(settings, Codec::Binary);
                    let config = transport.client_config().unwrap();
                    let result = AuthServiceClient::new(transport, config)
                        .revoke_self(Default::default())
                        .await;
                    assert_eq!(result.is_ok(), expected, "Connect: {}", spec["name"]);
                }
                Protocol::H2 => {
                    let http = http_client(&tls, protocol);
                    let result = http
                        .get(
                            &settings.policy(true),
                            &format!("{}/api/v2/objects/fixture", base.serialized()),
                            Binding::object(1, "application/proto"),
                        )
                        .await;
                    if expected {
                        assert!(matches!(result, Ok(Outcome::Success(_))));
                    } else {
                        assert!(matches!(result, Err(Error::Transport(_))));
                    }
                }
            }
            let records = server.records.lock().unwrap();
            assert_eq!(records.len(), usize::from(expected), "{}", spec["name"]);
            for record in records.iter() {
                assert_eq!(record.version, protocol.version());
                assert!(!record.headers.contains_key("authorization"));
            }
        }
    });
}
