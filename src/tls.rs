//! TLS trust configuration for outbound HTTPS requests.
//!
//! Every reqwest client trusts three sources of root certificates:
//! 1. the bundled Mozilla (webpki) roots,
//! 2. the operating system's trust store (macOS keychain, Windows certificate
//!    store, Linux certificate files) and, on every platform, the files named by
//!    `SSL_CERT_FILE` / `SSL_CERT_DIR` (loaded with `rustls-native-certs`),
//! 3. extra PEM roots from `--ca_cert` / profile `ca_cert` /
//!    `DISCOURSE_MCP_CA_CERT`.
//!
//! The native roots are loaded here rather than through reqwest's
//! `rustls-tls-native-roots` feature so that a failure to read the OS store only
//! produces a warning and the bundled roots are kept.

use std::sync::OnceLock;

use anyhow::{Context, bail};

/// Environment variable naming a PEM bundle of extra root certificates.
pub const CA_CERT_ENV: &str = "DISCOURSE_MCP_CA_CERT";

/// Extra root certificates (DER) configured by the user.
#[derive(Clone, Debug, Default)]
pub struct TlsConfig {
    extra_roots: Vec<Vec<u8>>,
    source: Option<String>,
}

impl TlsConfig {
    /// Load a PEM bundle (one or more certificates) as extra roots.
    pub fn from_ca_file(path: &str) -> anyhow::Result<Self> {
        let full = crate::config::expand_home(path);
        let bytes = std::fs::read(&full)
            .with_context(|| format!("cannot read CA certificate file {path}"))?;
        let certs = reqwest::Certificate::from_pem_bundle(&bytes)
            .map_err(|e| anyhow::anyhow!("invalid PEM in CA certificate file {path}: {e}"))?;
        if certs.is_empty() {
            bail!("CA certificate file {path} contains no PEM certificates");
        }
        let mut extra_roots = Vec::new();
        for der in pem_certificates(&bytes) {
            if !is_valid_root(&der) {
                bail!(
                    "CA certificate file {path} contains a certificate that cannot be used as a trust root"
                );
            }
            extra_roots.push(der);
        }
        if extra_roots.is_empty() {
            bail!("CA certificate file {path} contains no PEM certificates");
        }
        Ok(Self {
            extra_roots,
            source: Some(path.to_string()),
        })
    }

    pub fn extra_root_count(&self) -> usize {
        self.extra_roots.len()
    }

    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// Build a reqwest client builder with all trusted roots applied.
    pub fn client_builder(&self) -> reqwest::ClientBuilder {
        let mut builder = reqwest::Client::builder().user_agent(crate::http::USER_AGENT);
        for der in native_roots() {
            if let Ok(c) = reqwest::Certificate::from_der(der) {
                builder = builder.add_root_certificate(c);
            }
        }
        for der in &self.extra_roots {
            if let Ok(c) = reqwest::Certificate::from_der(der) {
                builder = builder.add_root_certificate(c);
            }
        }
        builder
    }
}

/// Split a PEM buffer into DER certificates (ignores non-certificate blocks).
fn pem_certificates(bytes: &[u8]) -> Vec<Vec<u8>> {
    use rustls::pki_types::pem::PemObject;
    rustls::pki_types::CertificateDer::pem_slice_iter(bytes)
        .filter_map(Result::ok)
        .map(|c| c.as_ref().to_vec())
        .collect()
}

fn is_valid_root(der: &[u8]) -> bool {
    let mut store = rustls::RootCertStore::empty();
    store
        .add(rustls::pki_types::CertificateDer::from(der.to_vec()))
        .is_ok()
}

struct NativeRoots {
    certs: Vec<Vec<u8>>,
    warnings: Vec<String>,
}

static NATIVE: OnceLock<NativeRoots> = OnceLock::new();

fn load_native() -> NativeRoots {
    let result = rustls_native_certs::load_native_certs();
    let mut warnings = Vec::new();
    for e in &result.errors {
        warnings.push(format!(
            "could not load part of the OS certificate store: {e}"
        ));
    }
    let mut certs = Vec::new();
    let mut skipped = 0usize;
    for c in result.certs {
        let der = c.as_ref().to_vec();
        if is_valid_root(&der) {
            certs.push(der);
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        warnings.push(format!(
            "skipped {skipped} unparsable certificate(s) from the OS certificate store"
        ));
    }
    NativeRoots { certs, warnings }
}

fn native_roots() -> &'static [Vec<u8>] {
    &NATIVE.get_or_init(load_native).certs
}

/// Warnings from loading the OS trust store (logged once at startup).
pub fn native_root_warnings() -> &'static [String] {
    &NATIVE.get_or_init(load_native).warnings
}

pub fn native_root_count() -> usize {
    native_roots().len()
}
