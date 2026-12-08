//! Internal/corporate CA support: a local HTTPS server whose certificate is
//! signed by a throwaway CA. The server must fail to validate `--site` without
//! the CA, succeed with `--ca_cert`, and succeed when `SSL_CERT_FILE` names the CA.

use std::process::Stdio;
use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const BIN: &str = env!("CARGO_BIN_EXE_discourse-mcp");

struct Pki {
    ca_pem: String,
    server_chain: Vec<rustls::pki_types::CertificateDer<'static>>,
    server_key: rustls::pki_types::PrivateKeyDer<'static>,
}

fn pki() -> Pki {
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "discourse-mcp-rs test CA");
    let ca_key = KeyPair::generate().unwrap();
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();

    let mut leaf_params =
        CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "localhost");
    let leaf_key = KeyPair::generate().unwrap();
    let issuer = Issuer::from_params(&ca_params, &ca_key);
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    Pki {
        ca_pem: ca_cert.pem(),
        server_chain: vec![leaf_cert.der().clone(), ca_cert.der().clone()],
        server_key: rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
    }
}

/// Minimal HTTPS server answering every request with a Discourse-like about.json.
async fn https_server(pki: &Pki) -> u16 {
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(pki.server_chain.clone(), pki.server_key.clone_key())
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                // Read until the end of the request headers.
                let mut seen = Vec::new();
                loop {
                    let n = match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    seen.extend_from_slice(&buf[..n]);
                    if seen.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let body = r#"{"about":{"title":"Internal CA Forum"}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    port
}

struct Run {
    code: Option<i32>,
    stderr: String,
}

/// Start the binary over stdio with `--site`, do an MCP handshake, and collect stderr.
async fn run_site(site: &str, extra: &[&str], envs: &[(&str, &str)]) -> Run {
    let mut cmd = std::process::Command::new(BIN);
    cmd.args(["--site", site, "--log_level", "debug"])
        .args(extra)
        .env_remove("DISCOURSE_MCP_CA_CERT")
        .env_remove("SSL_CERT_FILE")
        .env_remove("SSL_CERT_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().unwrap();
        let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
        let _ = stdin.write_all(format!("{init}\n").as_bytes());
        // Dropping stdin ends the session once startup finished.
    }
    let out = child.wait_with_output().unwrap();
    Run {
        code: out.status.code(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_ca_requires_trust_unless_ca_cert_or_ssl_cert_file() {
    let pki = pki();
    let port = https_server(&pki).await;
    let site = format!("https://localhost:{port}");
    let dir = tempfile::tempdir().unwrap();
    let ca_path = dir.path().join("ca.pem");
    std::fs::write(&ca_path, &pki.ca_pem).unwrap();
    let ca = ca_path.to_str().unwrap();

    // 1. Without the CA: startup fails with a TLS error.

    let r = run_site(&site, &[], &[]).await;
    assert_eq!(
        r.code,
        Some(1),
        "expected failure without CA:\n{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("Failed to validate --site"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.to_lowercase().contains("unknownissuer")
            || r.stderr.to_lowercase().contains("invalid peer certificate")
            || r.stderr.contains("fetch failed"),
        "{}",
        r.stderr
    );

    // 2. With --ca_cert.
    let r = run_site(&site, &["--ca_cert", ca], &[]).await;
    assert_eq!(r.code, Some(0), "--ca_cert should succeed:\n{}", r.stderr);
    assert!(r.stderr.contains("Tethered to site"), "{}", r.stderr);

    // 3. With the dashed spelling and the environment variable.
    let r = run_site(&site, &["--ca-cert", ca], &[]).await;
    assert_eq!(r.code, Some(0), "--ca-cert should succeed:\n{}", r.stderr);
    let r = run_site(&site, &[], &[("DISCOURSE_MCP_CA_CERT", ca)]).await;
    assert_eq!(
        r.code,
        Some(0),
        "DISCOURSE_MCP_CA_CERT should succeed:\n{}",
        r.stderr
    );

    // 4. With SSL_CERT_FILE (honoured by rustls-native-certs on all platforms).
    let r = run_site(&site, &[], &[("SSL_CERT_FILE", ca)]).await;
    assert_eq!(
        r.code,
        Some(0),
        "SSL_CERT_FILE should succeed:\n{}",
        r.stderr
    );
    assert!(r.stderr.contains("Tethered to site"), "{}", r.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn ca_cert_errors_are_clear() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.pem");
    let r = run_site(
        "https://localhost:1",
        &["--ca_cert", missing.to_str().unwrap()],
        &[],
    )
    .await;
    assert_eq!(r.code, Some(1));
    assert!(
        r.stderr.contains("cannot read CA certificate file"),
        "{}",
        r.stderr
    );

    let empty = dir.path().join("empty.pem");
    std::fs::write(&empty, "not a certificate\n").unwrap();
    let r = run_site(
        "https://localhost:1",
        &["--ca_cert", empty.to_str().unwrap()],
        &[],
    )
    .await;
    assert_eq!(r.code, Some(1));
    assert!(
        r.stderr.contains("contains no PEM certificates"),
        "{}",
        r.stderr
    );
}
