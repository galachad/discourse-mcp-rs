//! Tool-result builders, shared error mapping, access checks and the per-key
//! write/read rate limiter, mirroring `util/json_response.ts`, `util/access.ts`
//! and `tools/builtin/common/helpers.ts`.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::http::http_error;
use crate::site::SiteState;

/// A tool outcome: the full MCP `CallToolResult` JSON.
pub type Out = Value;

pub fn json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

pub fn json_response(data: Value) -> Out {
    json!({ "content": [{ "type": "text", "text": json_text(&data) }] })
}

pub fn structured_response(data: Value) -> Out {
    let text = json_text(&data);
    json!({ "content": [{ "type": "text", "text": text }], "structuredContent": data })
}

pub fn json_error(message: impl Into<String>, details: Option<Value>) -> Out {
    let mut m = Map::new();
    m.insert("error".into(), Value::String(message.into()));
    if let Some(Value::Object(d)) = details {
        for (k, v) in d {
            m.insert(k, v);
        }
    }
    json!({ "content": [{ "type": "text", "text": json_text(&Value::Object(m)) }], "isError": true })
}

/// Plain-text error result (what the SDK produces for a thrown handler error).
pub fn text_error(message: impl Into<String>) -> Out {
    json!({ "content": [{ "type": "text", "text": message.into() }], "isError": true })
}

pub fn validation_error(path: &str, message: &str) -> Out {
    json_error(
        "Validation failed",
        Some(json!({ "issues": [{ "path": path, "message": message }] })),
    )
}

pub fn validation_issues(issues: Vec<(String, String)>) -> Out {
    let list: Vec<Value> = issues
        .into_iter()
        .map(|(p, m)| json!({ "path": p, "message": m }))
        .collect();
    json_error("Validation failed", Some(json!({ "issues": list })))
}

/// `e?.message || String(e)`.
pub fn msg(e: &anyhow::Error) -> String {
    e.to_string()
}

pub fn status_code_name(status: u16) -> &'static str {
    match status {
        400 => "invalid_parameters",
        401 => "authentication_required",
        403 => "insufficient_permission",
        404 => "resource_unavailable",
        409 => "conflict",
        422 => "invalid_parameters",
        429 => "rate_limited",
        _ => "upstream_error",
    }
}

pub fn upstream_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(h) = http_error(e) {
        let mut d = Map::new();
        d.insert("code".into(), json!(status_code_name(h.status)));
        d.insert("status".into(), json!(h.status));
        if h.status == 429 {
            let serialized = match &h.body {
                Value::String(s) => s.clone(),
                other => json_text(other),
            };
            let re = regex::Regex::new(
                r"(?i)(?:wait|retry(?: after)?)[^0-9]{0,20}(\d+)\s*(?:seconds?|secs?)",
            )
            .unwrap();
            if let Some(c) = re.captures(&serialized) {
                if let Ok(n) = c[1].parse::<u64>() {
                    d.insert("retry_after_seconds".into(), json!(n));
                }
            }
            d.insert("retryable".into(), json!(true));
        }
        return json_error(format!("{action}: {}", h.message), Some(Value::Object(d)));
    }
    json_error(
        format!("{action}: {}", msg(e)),
        Some(json!({ "code": "request_failed" })),
    )
}

pub fn mutation_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(h) = http_error(e) {
        let mut d = Map::new();
        d.insert(
            "code".into(),
            json!(if h.status == 400 || h.status == 422 {
                "invalid_parameters"
            } else {
                "upstream_error"
            }),
        );
        d.insert("status".into(), json!(h.status));
        if let Some(Value::Array(errs)) = h.body.get("errors") {
            let list: Vec<Value> = errs
                .iter()
                .filter(|x| x.is_string())
                .take(20)
                .cloned()
                .collect();
            if !list.is_empty() {
                d.insert("errors".into(), Value::Array(list));
            }
        }
        if let Some(Value::String(t)) = h.body.get("error_type") {
            d.insert("error_type".into(), json!(t));
        }
        return json_error(format!("{action}: {}", h.message), Some(Value::Object(d)));
    }
    upstream_error(action, e)
}

pub fn plugin_error(action: &str, plugin: &str, e: &anyhow::Error) -> Out {
    if let Some(h) = http_error(e) {
        if h.status == 404 {
            return json_error(
                format!("{action}: capability or resource unavailable"),
                Some(json!({
                    "code": "capability_or_resource_unavailable",
                    "status": 404,
                    "required_plugin": plugin,
                    "possible_causes": ["plugin or site feature is disabled", "resource is hidden", "resource does not exist"],
                })),
            );
        }
    }
    upstream_error(action, e)
}

// ---- access checks (util/access.ts) ----

fn require_site_auth(site: &SiteState, admin: bool) -> Option<Out> {
    let Some(base) = site.site_base() else {
        return Some(json_error(
            "No site selected. Call discourse_select_site first.",
            None,
        ));
    };
    let t = site.auth_type(Some(&base));
    if t == "none" {
        return Some(json_error(
            format!(
                "No auth configured for selected site ({base}). Add a matching auth_pairs entry and restart."
            ),
            None,
        ));
    }
    if admin && t != "api_key" && t != "user_api_key" {
        return Some(json_error(
            format!("Admin API key or admin user API key required for selected site ({base})."),
            None,
        ));
    }
    None
}

pub fn require_authenticated(site: &SiteState) -> Option<Out> {
    require_site_auth(site, false)
}

pub fn require_write(site: &SiteState, allow_writes: bool) -> Option<Out> {
    if !allow_writes {
        return Some(json_error(
            "Writes are disabled. Run with --allow_writes to enable.",
            None,
        ));
    }
    require_site_auth(site, false)
}

pub fn require_admin(site: &SiteState) -> Option<Out> {
    require_site_auth(site, true)
}

pub fn require_global_api_key(site: &SiteState, capability: &str) -> Option<Out> {
    if let Some(e) = require_site_auth(site, true) {
        return Some(e);
    }
    let base = site.site_base().unwrap_or_default();
    if site.auth_type(Some(&base)) != "api_key" {
        return Some(json_error(
            format!(
                "{capability} requires a global Discourse API key; a User API Key cannot provide this authority."
            ),
            None,
        ));
    }
    None
}

pub fn require_acting_user(site: &SiteState, author_username: Option<&str>) -> Option<Out> {
    match author_username {
        Some(u) if !u.is_empty() => require_global_api_key(site, "author_username"),
        _ => None,
    }
}

// ---- rate limiting ----

type Limiters = Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Instant>>>>>;

static LIMITERS: LazyLock<Limiters> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Run `op` exclusively for `key`, spacing operation starts by `interval_ms`.
pub async fn with_rate_limit<T, F>(key: &str, interval_ms: u64, op: F) -> T
where
    F: std::future::Future<Output = T>,
{
    let lock = LIMITERS
        .lock()
        .unwrap()
        .entry(key.to_string())
        .or_default()
        .clone();
    let mut last = lock.lock().await;
    if let Some(prev) = *last {
        let wait = Duration::from_millis(interval_ms).saturating_sub(prev.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
    *last = Some(Instant::now());
    op.await
}

pub async fn rate_limit(key: &str, interval_ms: u64) {
    with_rate_limit(key, interval_ms, async {}).await
}

/// `paginatedResponse(name, items, meta)`.
pub fn paginated(name: &str, items: Vec<Value>, meta: Value) -> Value {
    let mut m = Map::new();
    m.insert(name.into(), Value::Array(items));
    m.insert("meta".into(), meta);
    Value::Object(m)
}

/// An SDK-level input validation failure (zod refinement/transform issue):
/// `MCP error -32602: Input validation error: Invalid arguments for tool T: msg at path`.
pub fn input_error(tool: &str, issues: &[(String, String)]) -> Out {
    let text = issues
        .iter()
        .map(|(p, m)| {
            if p.is_empty() {
                m.clone()
            } else {
                format!("{m} at {p}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    text_error(format!(
        "MCP error -32602: Input validation error: Invalid arguments for tool {tool}: {text}"
    ))
}

/// A read GET spaced through the shared `discourse-api:{base}` 200 ms queue.
pub async fn paced_get(
    base: &str,
    client: &crate::http::HttpClient,
    path: &str,
) -> anyhow::Result<Value> {
    with_rate_limit(&format!("discourse-api:{base}"), 200, client.get(path)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpError;

    #[test]
    fn upstream_429_extracts_retry() {
        let e: anyhow::Error = HttpError {
            status: 429,
            message: "HTTP 429 Too Many Requests".into(),
            body: json!({"errors":["Please wait 12 seconds"]}),
        }
        .into();
        let out = upstream_error("X", &e);
        let text = out["content"][0]["text"].as_str().unwrap();
        let v: Value = serde_json::from_str(text).unwrap();
        assert_eq!(v["retry_after_seconds"], 12);
        assert_eq!(v["code"], "rate_limited");
        assert_eq!(v["error"], "X: HTTP 429 Too Many Requests");
    }

    #[tokio::test]
    async fn rate_limit_spaces_calls() {
        let start = Instant::now();
        rate_limit("t", 50).await;
        rate_limit("t", 50).await;
        rate_limit("t", 50).await;
        assert!(start.elapsed() >= Duration::from_millis(95));
    }
}
