//! Selected-site state and per-site HTTP clients with matched credentials.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::http::{AuthMode, HttpClient};
use crate::logger::Logger;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AuthOverride {
    pub site: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_api_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_basic_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_basic_pass: Option<String>,
}

/// Normalize a site URL: drop query/hash and trailing slashes.
pub fn normalize_base(url: &str) -> anyhow::Result<String> {
    let mut u = url::Url::parse(url).map_err(|_| anyhow::anyhow!("Invalid URL"))?;
    u.set_query(None);
    u.set_fragment(None);
    if u.path() != "/" {
        let p = u.path().trim_end_matches('/').to_string();
        u.set_path(&p);
    }
    let s = u.to_string();
    Ok(s.strip_suffix('/').map(str::to_string).unwrap_or(s))
}

pub struct SiteState {
    logger: Arc<Logger>,
    timeout_ms: u64,
    overrides: Vec<AuthOverride>,
    tls: crate::tls::TlsConfig,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    current: Option<(String, Arc<HttpClient>)>,
    cache: HashMap<String, Arc<HttpClient>>,
}

impl SiteState {
    pub fn new(logger: Arc<Logger>, timeout_ms: u64, overrides: Vec<AuthOverride>) -> Self {
        Self::with_tls(logger, timeout_ms, overrides, crate::tls::TlsConfig::default())
    }

    pub fn with_tls(
        logger: Arc<Logger>,
        timeout_ms: u64,
        overrides: Vec<AuthOverride>,
        tls: crate::tls::TlsConfig,
    ) -> Self {
        Self {
            logger,
            timeout_ms,
            overrides,
            tls,
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn site_base(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .current
            .as_ref()
            .map(|(b, _)| b.clone())
    }

    pub fn ensure_selected(&self) -> anyhow::Result<(String, Arc<HttpClient>)> {
        self.inner
            .lock()
            .unwrap()
            .current
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No site selected. Call discourse_select_site first."))
    }

    pub fn auth_type(&self, site: Option<&str>) -> &'static str {
        let base = match site {
            Some(s) => normalize_base(s).ok(),
            None => self.site_base(),
        };
        let Some(base) = base else { return "none" };
        resolve_auth(self.find_override(&base)).kind()
    }

    pub fn build_client(&self, site: &str) -> anyhow::Result<(String, Arc<HttpClient>)> {
        let base = normalize_base(site)?;
        if let Some(c) = self.inner.lock().unwrap().cache.get(&base) {
            return Ok((base, c.clone()));
        }
        let m = self.find_override(&base);
        let auth = resolve_auth(m);
        let basic = m.and_then(|o| match (&o.http_basic_user, &o.http_basic_pass) {
            (Some(u), Some(p)) if !u.is_empty() && !p.is_empty() => Some((u.clone(), p.clone())),
            _ => None,
        });
        let client = Arc::new(HttpClient::with_tls(
            &base,
            self.timeout_ms,
            self.logger.clone(),
            auth,
            basic,
            &self.tls,
        )?);
        self.inner
            .lock()
            .unwrap()
            .cache
            .insert(base.clone(), client.clone());
        Ok((base, client))
    }

    pub fn select(&self, site: &str) -> anyhow::Result<(String, Arc<HttpClient>)> {
        let (base, client) = self.build_client(site)?;
        self.inner.lock().unwrap().current = Some((base.clone(), client.clone()));
        Ok((base, client))
    }

    fn find_override(&self, base: &str) -> Option<&AuthOverride> {
        self.overrides.iter().find(|o| {
            normalize_base(&o.site).map(|b| b == base).unwrap_or(false)
                || same_origin(&o.site, base)
        })
    }
}

fn resolve_auth(m: Option<&AuthOverride>) -> AuthMode {
    if let Some(o) = m {
        if let Some(k) = o.user_api_key.as_ref().filter(|k| !k.is_empty()) {
            return AuthMode::UserApiKey {
                key: k.clone(),
                client_id: o.user_api_client_id.clone(),
            };
        }
        if let Some(k) = o.api_key.as_ref().filter(|k| !k.is_empty()) {
            return AuthMode::ApiKey {
                key: k.clone(),
                username: o.api_username.clone(),
            };
        }
    }
    AuthMode::None
}

fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(ua), Ok(ub)) => {
            ua.scheme() == ub.scheme()
                && ua.host_str() == ub.host_str()
                && ua.port_or_known_default() == ub.port_or_known_default()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        assert_eq!(normalize_base("https://x.org/").unwrap(), "https://x.org");
        assert_eq!(
            normalize_base("https://x.org/forum/?a=1#h").unwrap(),
            "https://x.org/forum"
        );
    }

    #[test]
    fn user_api_key_wins() {
        let s = SiteState::new(
            Arc::new(Logger::new(crate::logger::LogLevel::Silent)),
            1000,
            vec![AuthOverride {
                site: "https://x.org".into(),
                api_key: Some("a".into()),
                user_api_key: Some("u".into()),
                ..Default::default()
            }],
        );
        assert_eq!(s.auth_type(Some("https://x.org/")), "user_api_key");
        assert_eq!(s.auth_type(Some("https://y.org")), "none");
        assert_eq!(s.auth_type(None), "none");
    }
}
