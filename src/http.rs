//! Discourse HTTP client: auth headers, timeouts, retry/backoff on 429/5xx,
//! a small GET cache, and JSON/text response decoding.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::logger::Logger;

pub const USER_AGENT: &str = concat!(
    "Discourse-MCP-rs/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/galachad/discourse-mcp-rs)"
);

#[derive(Clone, Debug, PartialEq)]
pub enum AuthMode {
    None,
    ApiKey {
        key: String,
        username: Option<String>,
    },
    UserApiKey {
        key: String,
        client_id: Option<String>,
    },
}

impl AuthMode {
    pub fn kind(&self) -> &'static str {
        match self {
            AuthMode::None => "none",
            AuthMode::ApiKey { .. } => "api_key",
            AuthMode::UserApiKey { .. } => "user_api_key",
        }
    }
}

/// An HTTP error with the upstream status and (parsed) body.
#[derive(Debug, Clone)]
pub struct HttpError {
    pub status: u16,
    pub message: String,
    pub body: Value,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HttpError {}

pub fn http_error(err: &anyhow::Error) -> Option<&HttpError> {
    err.downcast_ref::<HttpError>()
}

#[derive(Clone, Default)]
pub struct Opts {
    pub headers: Vec<(String, String)>,
    pub retries: bool,
    pub expected_status: Option<u16>,
    /// Log a 404 response at debug level instead of error (for optional
    /// endpoints such as `/ai/tools`, which is absent without the AI plugin).
    pub quiet_404: bool,
}

pub enum Body {
    None,
    Json(Value),
    Multipart(reqwest::multipart::Form),
}

pub struct HttpClient {
    base: url::Url,
    timeout: Duration,
    logger: Arc<Logger>,
    auth: AuthMode,
    basic: Option<(String, String)>,
    client: reqwest::Client,
    cache: Mutex<HashMap<String, (Value, Instant)>>,
}

impl HttpClient {
    pub fn new(
        base_url: &str,
        timeout_ms: u64,
        logger: Arc<Logger>,
        auth: AuthMode,
        basic: Option<(String, String)>,
    ) -> anyhow::Result<Self> {
        Self::with_tls(base_url, timeout_ms, logger, auth, basic, &crate::tls::TlsConfig::default())
    }

    pub fn with_tls(
        base_url: &str,
        timeout_ms: u64,
        logger: Arc<Logger>,
        auth: AuthMode,
        basic: Option<(String, String)>,
        tls: &crate::tls::TlsConfig,
    ) -> anyhow::Result<Self> {
        let mut base = url::Url::parse(base_url)?;
        if !base.path().ends_with('/') {
            let p = format!("{}/", base.path());
            base.set_path(&p);
        }
        let client = tls.client_builder().build()?;
        Ok(Self {
            base,
            timeout: Duration::from_millis(timeout_ms),
            logger,
            auth,
            basic,
            client,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn url_for(&self, path: &str) -> String {
        let lower = path.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return url::Url::parse(path)
                .map(|u| u.to_string())
                .unwrap_or_else(|_| path.to_string());
        }
        let rel = path.trim_start_matches('/');
        self.base
            .join(rel)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| format!("{}{}", self.base, rel))
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut h = vec![("Accept".to_string(), "application/json".to_string())];
        match &self.auth {
            AuthMode::ApiKey { key, username } => {
                h.push(("Api-Key".into(), key.clone()));
                if let Some(u) = username {
                    h.push(("Api-Username".into(), u.clone()));
                }
            }
            AuthMode::UserApiKey { key, client_id } => {
                h.push(("User-Api-Key".into(), key.clone()));
                if let Some(c) = client_id {
                    h.push(("User-Api-Client-Id".into(), c.clone()));
                }
            }
            AuthMode::None => {}
        }
        if let Some((u, p)) = &self.basic {
            use base64::Engine;
            let enc = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
            h.push(("Authorization".into(), format!("Basic {enc}")));
        }
        h
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.request(
            Method::GET,
            path,
            Body::None,
            Opts {
                retries: true,
                ..Default::default()
            },
        )
        .await
    }

    /// GET where a 404 is expected on some sites and logged at debug level.
    pub async fn get_quiet_404(&self, path: &str) -> anyhow::Result<Value> {
        self.request(
            Method::GET,
            path,
            Body::None,
            Opts {
                retries: true,
                quiet_404: true,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn get_with(
        &self,
        path: &str,
        headers: Vec<(String, String)>,
    ) -> anyhow::Result<Value> {
        self.request(
            Method::GET,
            path,
            Body::None,
            Opts {
                retries: true,
                headers,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn get_cached(&self, path: &str, ttl_ms: u64) -> anyhow::Result<Value> {
        let url = self.url_for(path);
        if let Some((v, exp)) = self.cache.lock().unwrap().get(&url) {
            if *exp > Instant::now() {
                return Ok(v.clone());
            }
        }
        let v = self.get(path).await?;
        self.cache.lock().unwrap().insert(
            url,
            (v.clone(), Instant::now() + Duration::from_millis(ttl_ms)),
        );
        Ok(v)
    }

    pub async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.request(
            Method::POST,
            path,
            Body::Json(body),
            Opts {
                retries: true,
                ..Default::default()
            },
        )
        .await
    }
    pub async fn post_with(
        &self,
        path: &str,
        body: Value,
        headers: Vec<(String, String)>,
    ) -> anyhow::Result<Value> {
        self.request(
            Method::POST,
            path,
            Body::Json(body),
            Opts {
                retries: true,
                headers,
                ..Default::default()
            },
        )
        .await
    }
    pub async fn post_no_retry(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.request(Method::POST, path, Body::Json(body), Opts::default())
            .await
    }
    pub async fn put(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.request(
            Method::PUT,
            path,
            Body::Json(body),
            Opts {
                retries: true,
                ..Default::default()
            },
        )
        .await
    }
    pub async fn put_with(
        &self,
        path: &str,
        body: Value,
        headers: Vec<(String, String)>,
    ) -> anyhow::Result<Value> {
        self.request(
            Method::PUT,
            path,
            Body::Json(body),
            Opts {
                retries: true,
                headers,
                ..Default::default()
            },
        )
        .await
    }
    pub async fn put_no_retry(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.request(Method::PUT, path, Body::Json(body), Opts::default())
            .await
    }
    pub async fn delete(&self, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let b = body.map(Body::Json).unwrap_or(Body::None);
        self.request(
            Method::DELETE,
            path,
            b,
            Opts {
                retries: true,
                ..Default::default()
            },
        )
        .await
    }
    pub async fn delete_no_retry(&self, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let b = body.map(Body::Json).unwrap_or(Body::None);
        self.request(Method::DELETE, path, b, Opts::default()).await
    }
    pub async fn post_multipart(
        &self,
        path: &str,
        form: reqwest::multipart::Form,
        expected_status: Option<u16>,
    ) -> anyhow::Result<Value> {
        self.request(
            Method::POST,
            path,
            Body::Multipart(form),
            Opts {
                expected_status,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Body,
        opts: Opts,
    ) -> anyhow::Result<Value> {
        let url = self.url_for(path);
        self.logger.debug(&format!("HTTP {method} {url}"));
        let max = if opts.retries { 3 } else { 1 };
        let deadline = Instant::now() + self.timeout;
        let json_body = match &body {
            Body::Json(v) => Some(serde_json::to_vec(v)?),
            _ => None,
        };
        let mut multipart = match body {
            Body::Multipart(f) => Some(f),
            _ => None,
        };
        let mut attempt = 0;
        let mut delay = 250u64;
        loop {
            let mut req = self.client.request(method.clone(), &url);
            let mut headers = self.headers();
            if json_body.is_some() {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            for (k, v) in &opts.headers {
                headers.retain(|(name, _)| !name.eq_ignore_ascii_case(k));
                headers.push((k.clone(), v.clone()));
            }
            if multipart.is_some() {
                headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            }
            for (k, v) in headers {
                req = req.header(k, v);
            }
            if let Some(b) = &json_body {
                req = req.body(b.clone());
            }
            if let Some(f) = multipart.take() {
                req = req.multipart(f);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let result = self
                .attempt(req, remaining, &method, &url, &opts)
                .await;
            match result {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let status = http_error(&e).map(|h| h.status);
                    let retryable = matches!(status, Some(s) if s == 429 || s >= 500);
                    if attempt < max - 1 && retryable {
                        attempt += 1;
                        self.logger.info(&format!(
                            "Retrying {method} {url} (attempt {attempt}/{}) after {delay}ms due to {}",
                            max - 1,
                            status.map(|s| s.to_string()).unwrap_or_else(|| "error".into())
                        ));
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        delay *= 2;
                        continue;
                    }
                    if attempt > 0 {
                        self.logger.error(&format!(
                            "Request failed after {} attempts: {method} {url}",
                            attempt + 1
                        ));
                    }
                    return Err(e);
                }
            }
        }
    }

    async fn attempt(
        &self,
        req: reqwest::RequestBuilder,
        remaining: Duration,
        method: &Method,
        url: &str,
        opts: &Opts,
    ) -> anyhow::Result<Value> {
        let expected = opts.expected_status;
        let timeout_msg = || {
            format!(
                "Request timeout after {}ms for {method} {url}",
                self.timeout.as_millis()
            )
        };
        if remaining.is_zero() {
            self.logger.error(&timeout_msg());
            anyhow::bail!(timeout_msg());
        }
        let fut = async {
            let res = req.send().await;
            let res = match res {
                Ok(r) => r,
                Err(e) => {
                    let msg = format!(
                        "Network error for {method} {url}: fetch failed. Possible causes: DNS resolution failure, network connectivity issue, SSL/TLS error, or server unreachable."
                    );
                    self.logger.error(&msg);
                    self.logger.error(&format!("Underlying cause: {e}"));
                    anyhow::bail!(msg);
                }
            };
            let status = res.status();
            // fetch's statusText: the server's reason phrase (empty over HTTP/2).
            let reason_owned = match res.extensions().get::<hyper::ext::ReasonPhrase>() {
                Some(r) => String::from_utf8_lossy(r.as_bytes()).into_owned(),
                None if res.version() == reqwest::Version::HTTP_2 => String::new(),
                None => status.canonical_reason().unwrap_or("").to_string(),
            };
            let reason = reason_owned.as_str();
            self.logger.debug(&format!(
                "HTTP {method} {url} -> {} {reason}",
                status.as_u16()
            ));
            if let Some(exp) = expected {
                if status.as_u16() != exp {
                    let text = res.text().await.unwrap_or_default();
                    return Err(HttpError {
                        status: status.as_u16(),
                        message: format!(
                            "Expected HTTP {exp}, received {} {reason}",
                            status.as_u16()
                        ),
                        body: safe_json(&text),
                    }
                    .into());
                }
            }
            if !status.is_success() {
                let text = res.text().await.unwrap_or_default();
                let msg = format!("HTTP {} {reason} for {method} {url}", status.as_u16());
                if opts.quiet_404 && status == StatusCode::NOT_FOUND {
                    self.logger.debug(&msg);
                } else {
                    self.logger.error(&msg);
                }
                return Err(HttpError {
                    status: status.as_u16(),
                    message: format!("HTTP {} {reason}", status.as_u16()),
                    body: safe_json(&text),
                }
                .into());
            }
            if status == StatusCode::NO_CONTENT {
                return Ok(Value::Object(Default::default()));
            }
            let ct = res
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let text = res.text().await?;
            if ct.contains("application/json") {
                let mut v: Value = serde_json::from_str(&text)?;
                crate::js::js_key_order(&mut v);
                Ok(v)
            } else {
                Ok(Value::String(text))
            }
        };
        match tokio::time::timeout(remaining, fut).await {
            Ok(r) => r,
            Err(_) => {
                self.logger.error(&timeout_msg());
                anyhow::bail!(timeout_msg())
            }
        }
    }
}

pub fn safe_json(text: &str) -> Value {
    crate::js::json_parse(text).unwrap_or_else(|| Value::String(text.to_string()))
}
