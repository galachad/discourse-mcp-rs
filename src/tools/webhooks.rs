//! Webhook administration tools (tools/builtin/webhooks/*).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::args::Args;
use crate::ctx::Ctx;
use crate::http::{HttpClient, http_error};
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

static CREDENTIAL_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[_-])(?:secret|token|password|passphrase|private[_-]?key|access[_-]?key|api[_-]?key|credentials?|authorization|cookies?)(?:$|[_-])").unwrap()
});
static USERINFO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)[^/@\s]+@").unwrap());
static SECRET_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(^|\n)(authorization|cookie|set-cookie|x-api-key)\s*:[^\n]*").unwrap()
});
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)-----BEGIN [^-]*PRIVATE KEY-----[\s\S]*?-----END [^-]*PRIVATE KEY-----")
        .unwrap()
});

#[derive(Clone, Default)]
pub struct Catalog {
    event_types: Vec<(f64, String)>,
    content_types: Vec<(f64, String)>,
    delivery_statuses: Vec<(f64, String)>,
}

impl Catalog {
    fn to_json(&self) -> Value {
        let rows = |v: &Vec<(f64, String)>| {
            Value::Array(
                v.iter()
                    .map(|(id, n)| json!({ "id": num_value(*id), "name": n }))
                    .collect(),
            )
        };
        json!({
            "event_types": rows(&self.event_types),
            "content_types": rows(&self.content_types),
            "delivery_statuses": rows(&self.delivery_statuses),
        })
    }
}

fn fingerprint(raw: &str) -> String {
    let d = Sha256::digest(raw.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// `sanitizeWebhookUrl` → (payload_url, payload_url_origin, destination_fingerprint).
fn sanitize_url(raw: Option<&Value>) -> (Value, Value, Value) {
    let Some(Value::String(raw)) = raw else {
        return (Value::Null, Value::Null, Value::Null);
    };
    let fp = json!(fingerprint(raw));
    match url::Url::parse(raw) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_fragment(None);
            let mut keys: Vec<String> = Vec::new();
            for (k, _) in u.query_pairs() {
                if !keys.contains(&k.to_string()) {
                    keys.push(k.to_string());
                }
            }
            if !keys.is_empty() {
                let mut q = u.query_pairs_mut();
                q.clear();
                for k in &keys {
                    q.append_pair(k, "[redacted]");
                }
            }
            let origin = u.origin().ascii_serialization();
            (json!(u.to_string()), json!(origin), fp)
        }
        Err(_) => (Value::Null, Value::Null, fp),
    }
}

/// `Number(item?.id ?? item)`.
fn number_id(item: &Value) -> f64 {
    match get(item, "id").filter(|x| !x.is_null()) {
        Some(id) => to_number(Some(id)),
        None => to_number(Some(item)),
    }
}

fn id_list(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Array(a)) => Value::Array(
            a.iter()
                .map(number_id)
                .filter(|f| is_js_integer(*f))
                .take(100)
                .map(num_value)
                .collect(),
        ),
        _ => json!([]),
    }
}

fn named(v: Option<&Value>, catalog: &[(f64, String)]) -> Value {
    let id = match v {
        None => f64::NAN,
        Some(x) => number_id(x),
    };
    let found = catalog.iter().find(|(cid, _)| *cid == id);
    let name = match found {
        Some((_, n)) => json!(n),
        None => match v.and_then(|x| get(x, "name")) {
            Some(Value::String(s)) => json!(slice_chars(s, 200)),
            _ => Value::Null,
        },
    };
    json!({ "id": if is_js_integer(id) { num_value(id) } else { Value::Null }, "name": name })
}

fn catalog_rows(v: Option<&Value>) -> Vec<(f64, String)> {
    let source: Vec<Value> = match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => o
            .values()
            .flat_map(|g| g.as_array().cloned().unwrap_or_default())
            .collect(),
        _ => vec![],
    };
    let mut out: Vec<(f64, String)> = Vec::new();
    for item in &source {
        let id = match coal(&[get(item, "id"), get(item, "value")]) {
            Some(x) => to_number(Some(&x)),
            None => f64::NAN,
        };
        let name = slice_chars(
            &coal_nn(&[get(item, "name"), get(item, "label"), get(item, "value")])
                .map(|x| js_string(&x))
                .unwrap_or_default(),
            200,
        );
        if is_js_integer(id) && !name.is_empty() && !out.iter().any(|(o, _)| *o == id) {
            out.push((id, name));
        }
    }
    out.truncate(200);
    out
}

fn extract_catalog(data: &Value) -> Catalog {
    let extras = coal_or(
        &[get(data, "extras"), path(data, &["meta", "extras"])],
        json!({}),
    );
    let pick = |keys: &[&str]| {
        catalog_rows(coal(&keys.iter().map(|k| get(&extras, k)).collect::<Vec<_>>()).as_ref())
    };
    Catalog {
        event_types: pick(&[
            "grouped_event_types",
            "web_hook_event_types",
            "event_types",
            "default_event_types",
        ]),
        content_types: pick(&["content_types", "web_hook_content_types"]),
        delivery_statuses: pick(&["delivery_statuses", "web_hook_delivery_statuses"]),
    }
}

fn unwrap_webhook(data: &Value) -> Value {
    coal_or(
        &[get(data, "web_hook"), get(data, "webhook"), Some(data)],
        Value::Null,
    )
}

fn webhook_rows(data: &Value) -> Vec<Value> {
    match coal(&[get(data, "web_hooks"), get(data, "webhooks")]) {
        Some(Value::Array(a)) => a,
        _ => vec![],
    }
}

fn project_webhook(raw: &Value, c: &Catalog) -> Value {
    let (url, origin, fp) = sanitize_url(get(raw, "payload_url"));
    let raw_events = coal(&[
        get(raw, "web_hook_event_types"),
        get(raw, "event_types"),
        get(raw, "web_hook_event_type_ids"),
    ]);
    let events: Vec<Value> = match &raw_events {
        Some(Value::Array(a)) => a
            .iter()
            .map(|i| named(Some(i), &c.event_types))
            .filter(|n| !n["id"].is_null())
            .take(100)
            .collect(),
        _ => vec![],
    };
    let id = to_number(get(raw, "id"));
    let mut m = Map::new();
    m.insert(
        "id".into(),
        if is_js_integer(id) {
            num_value(id)
        } else {
            Value::Null
        },
    );
    m.insert("payload_url".into(), url);
    m.insert("payload_url_origin".into(), origin);
    m.insert("destination_fingerprint".into(), fp);
    m.insert(
        "content_type".into(),
        named(get(raw, "content_type"), &c.content_types),
    );
    m.insert(
        "last_delivery_status".into(),
        named(get(raw, "last_delivery_status"), &c.delivery_statuses),
    );
    m.insert(
        "active".into(),
        json!(get(raw, "active") == Some(&Value::Bool(true))),
    );
    m.insert(
        "wildcard_web_hook".into(),
        json!(get(raw, "wildcard_web_hook") == Some(&Value::Bool(true))),
    );
    m.insert(
        "verify_certificate".into(),
        json!(get(raw, "verify_certificate") != Some(&Value::Bool(false))),
    );
    m.insert(
        "secret_configured".into(),
        json!(match get(raw, "secret") {
            Some(Value::String(s)) => !s.is_empty(),
            _ => get(raw, "secret_configured") == Some(&Value::Bool(true)),
        }),
    );
    m.insert(
        "category_ids".into(),
        id_list(coal(&[get(raw, "category_ids"), get(raw, "categories")]).as_ref()),
    );
    m.insert(
        "tag_ids".into(),
        id_list(coal(&[get(raw, "tag_ids"), get(raw, "tags")]).as_ref()),
    );
    m.insert(
        "group_ids".into(),
        id_list(coal(&[get(raw, "group_ids"), get(raw, "groups")]).as_ref()),
    );
    m.insert("event_types".into(), Value::Array(events));
    Value::Object(m)
}

fn redact_text(s: &str) -> String {
    let s = USERINFO.replace_all(s, "${1}[redacted]@");
    let s = SECRET_HEADER.replace_all(&s, "${1}${2}: [redacted]");
    PRIVATE_KEY
        .replace_all(&s, "[redacted private key]")
        .into_owned()
}

fn redact_object(v: &Value, depth: usize) -> Value {
    if depth > 8 {
        return json!("[truncated]");
    }
    match v {
        Value::Array(a) => Value::Array(
            a.iter()
                .take(100)
                .map(|x| redact_object(x, depth + 1))
                .collect(),
        ),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, child) in o.iter().take(100) {
                let val = if CREDENTIAL_KEY.is_match(k) {
                    json!("[redacted]")
                } else {
                    redact_object(child, depth + 1)
                };
                m.insert(slice_chars(k, 200), val);
            }
            Value::Object(m)
        }
        Value::String(s) => json!(redact_text(s)),
        other => other.clone(),
    }
}

fn content_preview(v: Option<&Value>, limit: usize) -> anyhow::Result<(String, bool)> {
    let redacted = match v {
        Some(Value::String(s)) => match json_parse(s) {
            Some(parsed) => serde_json::to_string(&redact_object(&parsed, 0))?,
            None => redact_text(s),
        },
        None => anyhow::bail!("Cannot read properties of undefined (reading 'slice')"),
        Some(other) => serde_json::to_string(&redact_object(other, 0))?,
    };
    let len = redacted.encode_utf16().count();
    Ok((slice_chars(&redacted, limit), len > limit))
}

fn header_object(v: Option<&Value>) -> Option<Map<String, Value>> {
    match v {
        Some(Value::String(s)) => match json_parse(s) {
            Some(Value::Object(o)) => Some(o),
            _ => None,
        },
        Some(Value::Object(o)) => Some(o.clone()),
        _ => None,
    }
}

fn header_names(v: Option<&Value>) -> Value {
    match header_object(v) {
        Some(h) => Value::Array(
            h.keys()
                .map(|k| json!(slice_chars(&k.to_lowercase(), 100)))
                .take(100)
                .collect(),
        ),
        None => json!([]),
    }
}

fn header_content_type(v: Option<&Value>) -> Value {
    let Some(h) = header_object(v) else {
        return Value::Null;
    };
    match h
        .iter()
        .find(|(k, _)| k.to_lowercase() == "content-type")
        .map(|(_, v)| v)
    {
        Some(Value::String(s)) => json!(slice_chars(s, 200)),
        _ => Value::Null,
    }
}

fn project_event(raw: &Value, include: bool, limit: usize) -> anyhow::Result<Value> {
    let payload = if include {
        Some(content_preview(get(raw, "payload"), limit)?)
    } else {
        None
    };
    let response = if include {
        Some(content_preview(get(raw, "response_body"), limit)?)
    } else {
        None
    };
    let or_null = |f: f64| {
        if f.is_nan() || f == 0.0 {
            Value::Null
        } else {
            num_value(f)
        }
    };
    let status = to_number(get(raw, "status"));
    let duration = to_number(get(raw, "duration"));
    let headers = coal(&[get(raw, "headers"), get(raw, "request_headers")]);
    let mut m = Map::new();
    m.insert("id".into(), or_null(to_number(get(raw, "id"))));
    m.insert(
        "webhook_id".into(),
        or_null(to_number(
            coal(&[get(raw, "web_hook_id"), get(raw, "webhook_id")]).as_ref(),
        )),
    );
    m.insert(
        "status".into(),
        if is_js_integer(status) {
            num_value(status)
        } else {
            Value::Null
        },
    );
    m.insert(
        "duration_ms".into(),
        if duration.is_finite() {
            num_value(duration)
        } else {
            Value::Null
        },
    );
    m.insert(
        "created_at".into(),
        match get(raw, "created_at") {
            Some(Value::String(s)) => json!(slice_chars(s, 100)),
            _ => Value::Null,
        },
    );
    m.insert(
        "redelivering".into(),
        json!(get(raw, "redelivering") == Some(&Value::Bool(true))),
    );
    let dest = coal(&[
        get(raw, "request_url"),
        get(raw, "url"),
        get(raw, "payload_url"),
    ]);
    m.insert("request_destination".into(), sanitize_url(dest.as_ref()).0);
    m.insert(
        "request_header_names".into(),
        header_names(headers.as_ref()),
    );
    m.insert(
        "response_header_names".into(),
        header_names(get(raw, "response_headers")),
    );
    m.insert("content_type".into(), header_content_type(headers.as_ref()));
    m.insert("content_included".into(), json!(include));
    let truncated = payload.as_ref().is_some_and(|p| p.1) || response.as_ref().is_some_and(|p| p.1);
    m.insert("content_truncated".into(), json!(truncated));
    m.insert(
        "content_may_contain_private_forum_data".into(),
        json!(include),
    );
    if let (Some(p), Some(r)) = (payload, response) {
        m.insert("request_payload_preview".into(), json!(p.0));
        m.insert("response_body_preview".into(), json!(r.0));
    }
    Ok(Value::Object(m))
}

async fn fetch_catalog(client: &HttpClient) -> anyhow::Result<Catalog> {
    Ok(extract_catalog(
        &client.get("/admin/api/web_hooks.json?offset=0").await?,
    ))
}

fn validate_destination(raw: &str, confirm_insecure: bool) -> Option<&'static str> {
    match url::Url::parse(raw) {
        Ok(u) => {
            if u.scheme() != "http" && u.scheme() != "https" {
                return Some("Only HTTP(S) webhook destinations are supported");
            }
            if !u.username().is_empty() || u.password().is_some_and(|p| !p.is_empty()) {
                return Some("Webhook URLs must not contain userinfo credentials");
            }
            if u.scheme() == "http" && !confirm_insecure {
                return Some("HTTP destinations require confirm_insecure_http=true");
            }
            None
        }
        Err(_) => Some("Webhook destination is malformed"),
    }
}

fn content_type_id(c: &Catalog, name: &str) -> Option<f64> {
    c.content_types
        .iter()
        .find(|(_, n)| n == name)
        .map(|(id, _)| *id)
}

fn unknown_events(c: &Catalog, ids: &[f64]) -> Vec<f64> {
    ids.iter()
        .filter(|id| !c.event_types.iter().any(|(e, _)| e == *id))
        .cloned()
        .collect()
}

fn validate_subscription(wildcard: bool, events: &[f64], confirm_wildcard: bool) -> Option<Out> {
    if wildcard {
        if !confirm_wildcard {
            return Some(json_error(
                "Wildcard subscriptions require confirm_wildcard=true",
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        if !events.is_empty() {
            return Some(json_error(
                "Wildcard and explicit event subscriptions cannot be combined",
                Some(json!({ "code": "invalid_parameters" })),
            ));
        }
    } else if events.is_empty() {
        return Some(json_error(
            "A non-wildcard webhook requires at least one event type",
            Some(json!({ "code": "invalid_parameters" })),
        ));
    }
    None
}

fn mutation_err(action: &str, e: &anyhow::Error, attempted: bool) -> Out {
    if !attempted {
        return upstream_error(action, e);
    }
    if let Some(h) = http_error(e) {
        let code = match h.status {
            400 | 422 => "invalid_parameters",
            401 => "authentication_required",
            403 => "insufficient_permission",
            404 => "resource_unavailable",
            409 => "conflict",
            429 => "rate_limited",
            _ => "upstream_error",
        };
        return json_error(
            format!("{action}: upstream rejected the request"),
            Some(json!({ "code": code, "status": h.status })),
        );
    }
    json_error(
        format!("{action}: the request failed after the mutation was attempted"),
        Some(
            json!({ "code": "outcome_unknown", "outcome_unknown": true, "guidance": "Re-read the affected webhook before retrying." }),
        ),
    )
}

fn precondition(message: &str, details: Value) -> Out {
    let mut m = Map::new();
    m.insert("code".into(), json!("precondition_failed"));
    if let Value::Object(d) = details {
        m.extend(d);
    }
    json_error(message, Some(Value::Object(m)))
}

fn admin_write(ctx: &Ctx) -> Option<Out> {
    require_write(&ctx.site, ctx.opts.allow_writes).or_else(|| require_admin(&ctx.site))
}

fn f64_list(a: &Args, k: &str) -> Option<Vec<f64>> {
    a.array(k)
        .map(|v| v.iter().map(|x| to_number(Some(x))).collect())
}

fn f64_json(v: &[f64]) -> Value {
    Value::Array(v.iter().map(|f| num_value(*f)).collect())
}

pub async fn list_webhooks(ctx: &Ctx, a: &Args) -> R {
    let offset = a.i64("offset").unwrap_or(0);
    let limit = a.i64("limit").unwrap_or(50).max(0) as usize;
    let active = a.bool("active");
    let status = a.string("delivery_status");
    let include_catalog = a.bool("include_catalog").unwrap_or(true);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let data = client.get(&format!("/admin/api/web_hooks.json{}", query_string(&[("offset", Some(json!(offset)))]))).await?;
        let catalog = extract_catalog(&data);
        let upstream = webhook_rows(&data);
        let mut rows: Vec<Value> = upstream.iter().map(|r| project_webhook(r, &catalog)).collect();
        if let Some(act) = active {
            rows.retain(|r| r["active"] == json!(act));
        }
        if let Some(s) = status.as_ref().filter(|s| !s.is_empty()) {
            rows.retain(|r| r["last_delivery_status"]["name"] == json!(s));
        }
        let matching = rows.len();
        rows.truncate(limit);
        let total = to_number(get(&data, "total_rows_web_hooks"));
        let truncated = matching > limit;
        let has_more = if total.is_finite() { ((offset + 50) as f64) < total } else { upstream.len() == 50 };
        let mut out = Map::new();
        let n = rows.len();
        out.insert("webhooks".into(), Value::Array(rows));
        if include_catalog {
            out.insert("catalog".into(), catalog.to_json());
        }
        out.insert(
            "meta".into(),
            json!({
                "offset": offset, "limit": limit, "returned": n, "matching_in_upstream_page": matching,
                "upstream_total": if total.is_finite() { num_value(total) } else { Value::Null },
                "local_filters_applied": active.is_some() || status.is_some(),
                "page_truncated": truncated,
                "next_offset": if truncated { Value::Null } else if has_more { json!(offset + 50) } else { Value::Null },
                "guidance": if truncated { json!("Increase limit to inspect all matching rows in this upstream page before continuing.") } else { Value::Null },
            }),
        );
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list webhooks", &e)))
}

pub async fn get_webhook(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("webhook_id").unwrap_or(0);
    let include = a.flag("include_catalog");
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let data = client
            .get(&format!("/admin/api/web_hooks/{id}.json"))
            .await?;
        let catalog = if include {
            fetch_catalog(&client).await?
        } else {
            extract_catalog(&data)
        };
        let mut out = Map::new();
        out.insert(
            "webhook".into(),
            project_webhook(&unwrap_webhook(&data), &catalog),
        );
        if include {
            out.insert("catalog".into(), catalog.to_json());
        }
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to get webhook", &e)))
}

pub async fn create_webhook(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = admin_write(ctx) {
            return Ok(e);
        }
        let payload_url = a.str("payload_url").unwrap_or_default().to_string();
        if let Some(err) = validate_destination(&payload_url, a.bool("confirm_insecure_http") == Some(true)) {
            return Ok(json_error(err, Some(json!({ "code": "invalid_parameters" }))));
        }
        let active = a.bool("active").unwrap_or(false);
        let verify = a.bool("verify_certificate").unwrap_or(true);
        let wildcard = a.bool("wildcard_web_hook").unwrap_or(false);
        let events = f64_list(a, "event_type_ids").unwrap_or_default();
        if active && a.bool("confirm_activate") != Some(true) {
            return Ok(json_error("Active creation requires confirm_activate=true", Some(json!({ "code": "confirmation_required" }))));
        }
        if !verify && a.bool("confirm_disable_tls_verification") != Some(true) {
            return Ok(json_error("Disabling TLS verification requires confirmation", Some(json!({ "code": "confirmation_required" }))));
        }
        if let Some(e) = validate_subscription(wildcard, &events, a.bool("confirm_wildcard") == Some(true)) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let catalog = fetch_catalog(&client).await?;
        let Some(ct) = content_type_id(&catalog, a.str("content_type").unwrap_or_default()) else {
            return Ok(json_error(
                "The selected content type is absent from the live catalog",
                Some(json!({ "code": "invalid_parameters" })),
            ));
        };
        let unknown = unknown_events(&catalog, &events);
        if !unknown.is_empty() {
            return Ok(json_error(
                "Unknown webhook event type IDs",
                Some(json!({ "code": "invalid_parameters", "unknown_event_type_ids": f64_json(&unknown) })),
            ));
        }
        let mut hook = Map::new();
        hook.insert("payload_url".into(), json!(payload_url));
        hook.insert("content_type".into(), num_value(ct));
        hook.insert("active".into(), json!(active));
        hook.insert("verify_certificate".into(), json!(verify));
        hook.insert("wildcard_web_hook".into(), json!(wildcard));
        hook.insert("web_hook_event_type_ids".into(), f64_json(&events));
        for k in ["category_ids", "tag_ids", "group_ids"] {
            hook.insert(k.into(), a.get(k).cloned().unwrap_or(json!([])));
        }
        if let Some(s) = a.get("secret") {
            hook.insert("secret".into(), s.clone());
        }
        attempted = true;
        let response = with_rate_limit(
            &format!("webhooks:{base}"),
            1000,
            client.post_no_retry("/admin/api/web_hooks.json", json!({ "web_hook": hook })),
        )
        .await?;
        Ok(json_response(json!({ "created": true, "webhook": project_webhook(&unwrap_webhook(&response), &catalog) })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to create webhook", &e, attempted)))
}

fn same_ids(a: Option<&Value>, b: Option<&Value>) -> bool {
    let sort = |mut v: Vec<f64>| {
        v.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        f64_json(&v)
    };
    let x = match a {
        Some(Value::Array(a)) => sort(a.iter().map(|v| to_number(Some(v))).collect()),
        _ => json!([]),
    };
    let y = match b {
        Some(Value::Array(b)) => sort(b.iter().map(number_id).collect()),
        _ => json!([]),
    };
    x == y
}

pub async fn update_webhook(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("webhook_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = admin_write(ctx) {
            return Ok(e);
        }
        let mutable = [
            "payload_url", "content_type", "secret", "active", "verify_certificate", "wildcard_web_hook", "event_type_ids",
            "category_ids", "tag_ids", "group_ids",
        ];
        let requested: Vec<&str> = mutable.iter().filter(|k| a.raw(k).is_some()).cloned().collect();
        if requested.is_empty() {
            return Ok(json_error("At least one mutable field is required", Some(json!({ "code": "no_change" }))));
        }
        let secret = a.str("secret");
        if let Some(s) = secret {
            if !s.is_empty() && s.encode_utf16().count() < 12 {
                return Ok(json_error(
                    "A non-empty webhook secret must be at least 12 characters",
                    Some(json!({ "code": "invalid_parameters" })),
                ));
            }
            if s.is_empty() && a.bool("confirm_clear_secret") != Some(true) {
                return Ok(json_error(
                    "Clearing the webhook secret requires confirm_clear_secret=true",
                    Some(json!({ "code": "confirmation_required" })),
                ));
            }
        }
        if let Some(u) = a.str("payload_url") {
            if let Some(err) = validate_destination(u, a.bool("confirm_insecure_http") == Some(true)) {
                return Ok(json_error(err, Some(json!({ "code": "invalid_parameters" }))));
            }
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let fresh = client.get(&format!("/admin/api/web_hooks/{id}.json")).await?;
        let raw = unwrap_webhook(&fresh);
        let before_identity = project_webhook(&raw, &extract_catalog(&fresh));
        if before_identity["destination_fingerprint"] != json!(a.str("expected_destination_fingerprint").unwrap_or_default())
            || before_identity["active"] != json!(a.flag("expected_active"))
        {
            return Ok(precondition("Webhook destination or active state changed", json!({ "webhook_id": id })));
        }
        if a.bool("active") == Some(true) && before_identity["active"] != json!(true) && a.bool("confirm_activate") != Some(true) {
            return Ok(json_error("Activation requires confirm_activate=true", Some(json!({ "code": "confirmation_required" }))));
        }
        if a.bool("verify_certificate") == Some(false)
            && get(&raw, "verify_certificate") != Some(&Value::Bool(false))
            && a.bool("confirm_disable_tls_verification") != Some(true)
        {
            return Ok(json_error("Disabling TLS verification requires confirmation", Some(json!({ "code": "confirmation_required" }))));
        }
        let current: Vec<(&str, Option<Value>)> = vec![
            ("event_type_ids", coal(&[get(&raw, "web_hook_event_type_ids"), get(&raw, "web_hook_event_types")])),
            ("category_ids", coal(&[get(&raw, "category_ids"), get(&raw, "categories")])),
            ("tag_ids", coal(&[get(&raw, "tag_ids"), get(&raw, "tags")])),
            ("group_ids", coal(&[get(&raw, "group_ids"), get(&raw, "groups")])),
        ];
        let changed: Vec<&str> = current
            .iter()
            .filter(|(k, cur)| a.raw(k).is_some() && !same_ids(a.raw(k), cur.as_ref()))
            .map(|(k, _)| *k)
            .collect();
        if !changed.is_empty() && a.bool("confirm_scope_replacement") != Some(true) {
            return Ok(json_error(
                "Relationship replacements require confirm_scope_replacement=true",
                Some(json!({ "code": "confirmation_required", "fields": changed })),
            ));
        }
        let catalog = fetch_catalog(&client).await?;
        let ct_name = a.str("content_type");
        let resolved = ct_name.map(|n| content_type_id(&catalog, n));
        if let Some(None) = resolved {
            return Ok(json_error(
                "The selected content type is absent from the live catalog",
                Some(json!({ "code": "invalid_parameters" })),
            ));
        }
        let resolved = resolved.flatten();
        let raw_bool = |k: &str, want: bool| get(&raw, k) == Some(&Value::Bool(want));
        let scalar_changed = secret.is_some()
            || a.str("payload_url").is_some_and(|u| get(&raw, "payload_url") != Some(&json!(u)))
            || resolved.is_some_and(|r| r != to_number(get(&raw, "content_type")))
            || a.bool("active").is_some_and(|v| v != raw_bool("active", true))
            || a.bool("verify_certificate").is_some_and(|v| v == raw_bool("verify_certificate", false))
            || a.bool("wildcard_web_hook").is_some_and(|v| v != raw_bool("wildcard_web_hook", true));
        if !scalar_changed && changed.is_empty() {
            return Ok(json_error("The requested mutation is a no-op", Some(json!({ "code": "no_change" }))));
        }
        let target_wildcard = a.bool("wildcard_web_hook").unwrap_or(raw_bool("wildcard_web_hook", true));
        let target_events: Vec<f64> = match f64_list(a, "event_type_ids") {
            Some(v) => v,
            None => match &current[0].1 {
                Some(Value::Array(c)) => c.iter().map(number_id).collect(),
                _ => vec![],
            },
        };
        if a.raw("wildcard_web_hook").is_some() || a.raw("event_type_ids").is_some() {
            if let Some(e) = validate_subscription(target_wildcard, &target_events, a.bool("confirm_wildcard") == Some(true)) {
                return Ok(e);
            }
            let unknown = unknown_events(&catalog, &target_events);
            if !unknown.is_empty() {
                return Ok(json_error(
                    "Unknown webhook event type IDs",
                    Some(json!({ "code": "invalid_parameters", "unknown_event_type_ids": f64_json(&unknown) })),
                ));
            }
        }
        let mut hook = Map::new();
        if let Some(u) = a.get("payload_url") {
            hook.insert("payload_url".into(), u.clone());
        }
        if ct_name.is_some() {
            hook.insert("content_type".into(), resolved.map(num_value).unwrap_or(Value::Null));
        }
        for k in ["secret", "active", "verify_certificate", "wildcard_web_hook"] {
            if let Some(v) = a.raw(k) {
                hook.insert(k.into(), v.clone());
            }
        }
        if let Some(v) = a.raw("event_type_ids") {
            hook.insert("web_hook_event_type_ids".into(), v.clone());
        }
        for k in ["category_ids", "tag_ids", "group_ids"] {
            if let Some(v) = a.raw(k) {
                hook.insert(k.into(), v.clone());
            }
        }
        attempted = true;
        let response = with_rate_limit(
            &format!("webhooks:{base}"),
            1000,
            client.put_no_retry(&format!("/admin/api/web_hooks/{id}.json"), json!({ "web_hook": hook })),
        )
        .await?;
        let before = project_webhook(&raw, &catalog);
        Ok(json_response(json!({
            "updated": true, "before": before,
            "after": project_webhook(&unwrap_webhook(&response), &catalog),
            "requested_fields": requested,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to update webhook", &e, attempted)))
}

async fn guarded_identity(
    ctx: &Ctx,
    client: &HttpClient,
    id: i64,
    expected: &str,
) -> anyhow::Result<Result<Value, Out>> {
    let data = client
        .get(&format!("/admin/api/web_hooks/{id}.json"))
        .await?;
    let hook = project_webhook(&unwrap_webhook(&data), &extract_catalog(&data));
    let _ = ctx;
    if hook["destination_fingerprint"] != json!(expected) {
        return Ok(Err(precondition(
            "Webhook destination changed",
            json!({ "webhook_id": id }),
        )));
    }
    Ok(Ok(hook))
}

pub async fn delete_webhook(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("webhook_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = admin_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let hook = match guarded_identity(ctx, &client, id, a.str("expected_destination_fingerprint").unwrap_or_default()).await? {
            Ok(h) => h,
            Err(o) => return Ok(o),
        };
        attempted = true;
        with_rate_limit(&format!("webhooks:{base}"), 1000, client.delete_no_retry(&format!("/admin/api/web_hooks/{id}.json"), None))
            .await?;
        Ok(json_response(json!({
            "deleted": true, "webhook_id": id,
            "sanitized_payload_url": hook["payload_url"], "destination_fingerprint": hook["destination_fingerprint"],
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to delete webhook", &e, attempted)))
}

pub async fn list_webhook_events(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("webhook_id").unwrap_or(0);
    let status = a.str("status").unwrap_or("all").to_string();
    let offset = a.i64("offset").unwrap_or(0);
    let include = a.flag("include_content");
    let content_limit = a.i64("content_limit").unwrap_or(4000).max(0) as usize;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        if include && a.bool("confirm_sensitive_content") != Some(true) {
            return Ok(json_error(
                "Sensitive content requires confirm_sensitive_content=true",
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let q = query_string(&[
            ("status", Some(json!(status))),
            ("offset", Some(json!(offset))),
        ]);
        let data = client
            .get(&format!("/admin/api/web_hook_events/{id}.json{q}"))
            .await?;
        let source = arr(get(&data, "web_hook_events"));
        let limit = content_limit.min(ctx.max_read());
        let events = source
            .iter()
            .map(|e| project_event(e, include, limit))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let total = to_number(get(&data, "total_rows_web_hook_events"));
        let has_more = if total.is_finite() {
            ((offset + 50) as f64) < total
        } else {
            source.len() == 50
        };
        let n = events.len();
        Ok(json_response(json!({
            "events": events,
            "meta": {
                "offset": offset, "returned": n,
                "upstream_total": if total.is_finite() { num_value(total) } else { Value::Null },
                "next_offset": if has_more { json!(offset + 50) } else { Value::Null },
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list webhook events", &e)))
}

pub async fn ping_webhook(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("webhook_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = admin_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        if let Err(o) = guarded_identity(ctx, &client, id, a.str("expected_destination_fingerprint").unwrap_or_default()).await? {
            return Ok(o);
        }
        attempted = true;
        with_rate_limit(&format!("webhooks:{base}"), 1000, client.post_no_retry(&format!("/admin/api/web_hooks/{id}/ping.json"), json!({})))
            .await?;
        Ok(json_response(json!({
            "enqueued": true, "delivery_succeeded": null, "webhook_id": id,
            "guidance": "Inspect discourse_list_webhook_events for delivery status; enqueue success is not delivery success.",
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to ping webhook", &e, attempted)))
}

fn event_rows(data: &Value) -> Vec<Value> {
    match coal(&[get(data, "web_hook_events"), get(data, "events")]) {
        Some(Value::Array(a)) => a,
        _ => match data {
            Value::Array(a) => a.clone(),
            _ => vec![],
        },
    }
}

pub async fn redeliver_webhook_event(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("webhook_id").unwrap_or(0);
    let event_id = a.i64("event_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = admin_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        if let Err(o) = guarded_identity(ctx, &client, id, a.str("expected_destination_fingerprint").unwrap_or_default()).await? {
            return Ok(o);
        }
        let q = query_string(&[("ids", Some(json!([event_id])))]);
        let event_data = match client.get(&format!("/admin/api/web_hooks/{id}/events/bulk.json{q}")).await {
            Ok(d) => d,
            Err(e) if http_error(&e).is_some_and(|h| h.status == 404) => {
                return Ok(json_error(
                    "The event does not belong to this webhook or is unavailable",
                    Some(json!({ "code": "event_not_owned", "status": 404, "webhook_id": id, "event_id": event_id })),
                ));
            }
            Err(e) => return Err(e),
        };
        let matches: Vec<Value> = event_rows(&event_data)
            .into_iter()
            .filter(|ev| {
                let owner = coal_or(&[get(ev, "web_hook_id"), get(ev, "webhook_id")], json!(id));
                to_number(get(ev, "id")) == event_id as f64 && to_number(Some(&owner)) == id as f64
            })
            .collect();
        if matches.len() != 1 {
            return Ok(json_error(
                "The event does not belong to this webhook or is unavailable",
                Some(json!({ "code": "event_not_owned", "webhook_id": id, "event_id": event_id })),
            ));
        }
        let status = to_number(get(&matches[0], "status"));
        if status != a.i64("expected_event_status").unwrap_or(0) as f64 {
            return Ok(precondition("Webhook event status changed", json!({ "webhook_id": id, "event_id": event_id })));
        }
        if status == 0.0 {
            return Ok(json_error("Ping events must be sent with discourse_ping_webhook", Some(json!({ "code": "invalid_parameters" }))));
        }
        attempted = true;
        let response = with_rate_limit(
            &format!("webhooks:{base}"),
            1000,
            client.post_no_retry(&format!("/admin/api/web_hooks/{id}/events/{event_id}/redeliver.json"), json!({})),
        )
        .await?;
        let result = event_rows(&response)
            .into_iter()
            .next()
            .filter(|v| !v.is_null())
            .or_else(|| coal(&[get(&response, "web_hook_event"), Some(&response)]))
            .unwrap_or(Value::Null);
        Ok(json_response(json!({
            "redelivered": true, "webhook_id": id, "event_id": event_id,
            "event": project_event(&result, false, 1000)?, "delivery_guaranteed": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to redeliver webhook event", &e, attempted)))
}
