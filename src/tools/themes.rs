//! Theme administration tools (tools/builtin/themes/*).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::args::Args;
use crate::ctx::Ctx;
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

const OUTPUT_TEXT: usize = 20_000;
const OUTPUT_AGGREGATE: usize = 100_000;
const URL_LIMIT: usize = 10_000;
const BRANCH_LIMIT: usize = 500;
const AGGREGATE_FIELDS: usize = 4 * 1024 * 1024;
const ARCHIVE: usize = 25 * 1024 * 1024;
const ASSET: usize = 25 * 1024 * 1024;

static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:private[_-]?key|secret|password|token|authorization|api[_-]?key|public_key)",
    )
    .unwrap()
});
static USERINFO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)[^/@\s]+@").unwrap());
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)-----BEGIN [^-]*PRIVATE KEY-----[\s\S]*?-----END [^-]*PRIVATE KEY-----")
        .unwrap()
});

#[derive(Default)]
struct Trunc {
    truncated: bool,
    omitted: usize,
    included: usize,
}

fn value_or_null(v: Option<&Value>) -> Value {
    v.cloned().unwrap_or(Value::Null)
}

fn bool_or_null(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Bool(b)) => json!(b),
        _ => Value::Null,
    }
}

fn number_or_null(v: Option<&Value>) -> Value {
    match v {
        Some(n @ Value::Number(_)) => n.clone(),
        _ => Value::Null,
    }
}

fn safe_string(v: Option<&Value>, limit: usize, st: &mut Trunc) -> Value {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Value::Null;
    };
    let text = js_string(v);
    let text = USERINFO.replace_all(&text, "${1}[redacted]@");
    let mut text = PRIVATE_KEY
        .replace_all(&text, "[redacted private key]")
        .into_owned();
    if let Ok(mut u) = url::Url::parse(&text) {
        if !u.username().is_empty() || u.password().is_some_and(|p| !p.is_empty()) {
            let _ = u.set_username("[redacted]");
            let _ = u.set_password(None);
            text = u.to_string();
        }
    }
    let remaining = OUTPUT_AGGREGATE.saturating_sub(st.included);
    let allowed = limit.min(remaining);
    let len = utf16_len(&text);
    if len > allowed {
        st.truncated = true;
        st.omitted += len - allowed;
        text = utf16_slice(&text, allowed);
    }
    st.included += utf16_len(&text);
    json!(text)
}

fn sanitize(v: Option<&Value>, st: &mut Trunc, depth: usize) -> Value {
    if depth > 8 {
        return Value::Null;
    }
    match v {
        Some(s @ Value::String(_)) => safe_string(Some(s), OUTPUT_TEXT, st),
        Some(Value::Array(a)) => Value::Array(
            a.iter()
                .take(500)
                .map(|x| sanitize(Some(x), st, depth + 1))
                .collect(),
        ),
        Some(Value::Object(o)) => {
            let mut m = Map::new();
            for (k, child) in o.iter().take(500) {
                if SECRET_KEY.is_match(k) {
                    continue;
                }
                m.insert(k.clone(), sanitize(Some(child), st, depth + 1));
            }
            Value::Object(m)
        }
        other => value_or_null(other),
    }
}

pub fn unwrap_theme(payload: &Value) -> Map<String, Value> {
    let source = payload.as_object();
    if let Some(t) = source
        .and_then(|s| s.get("theme"))
        .and_then(Value::as_object)
    {
        return t.clone();
    }
    source.cloned().unwrap_or_default()
}

fn relation_summary(v: Option<&Value>) -> Value {
    let mut st = Trunc::default();
    Value::Array(
        arr(v)
            .iter()
            .take(200)
            .map(|item| {
                let row = item.as_object().cloned().unwrap_or_default();
                json!({ "id": value_or_null(row.get("id")), "name": safe_string(row.get("name"), 500, &mut st) })
            })
            .collect(),
    )
}

fn remote_projection(theme: &Map<String, Value>, st: &mut Trunc) -> Value {
    let remote = record(theme.get("remote_theme"));
    if remote.is_none() && !theme.contains_key("remote_theme_id") {
        return Value::Null;
    }
    let empty = Map::new();
    let s = remote.unwrap_or(&empty);
    let mut m = Map::new();
    m.insert(
        "id".into(),
        coal_or(&[s.get("id"), theme.get("remote_theme_id")], Value::Null),
    );
    m.insert(
        "url".into(),
        safe_string(s.get("remote_url"), URL_LIMIT, st),
    );
    m.insert(
        "branch".into(),
        safe_string(s.get("branch"), BRANCH_LIMIT, st),
    );
    m.insert(
        "local_version".into(),
        safe_string(s.get("local_version"), 500, st),
    );
    m.insert(
        "remote_version".into(),
        safe_string(s.get("remote_version"), 500, st),
    );
    m.insert(
        "commits_behind".into(),
        number_or_null(s.get("commits_behind")),
    );
    m.insert(
        "local_compat_ref".into(),
        safe_string(s.get("local_compat_ref"), 500, st),
    );
    m.insert(
        "remote_compat_ref".into(),
        safe_string(s.get("remote_compat_ref"), 500, st),
    );
    m.insert(
        "remote_updated_at".into(),
        value_or_null(s.get("remote_updated_at")),
    );
    m.insert("updated_at".into(), value_or_null(s.get("updated_at")));
    m.insert(
        "last_error".into(),
        safe_string(s.get("last_error_text"), OUTPUT_TEXT, st),
    );
    m.insert(
        "is_git".into(),
        bool_or_null(coal(&[s.get("is_git?"), s.get("is_git")]).as_ref()),
    );
    m.insert(
        "update_available".into(),
        match s.get("commits_behind") {
            Some(Value::Number(n)) => json!(n.as_f64().unwrap_or(0.0) > 0.0),
            _ => Value::Null,
        },
    );
    m.insert("auto_update".into(), bool_or_null(theme.get("auto_update")));
    m.insert(
        "theme_version".into(),
        safe_string(s.get("theme_version"), 500, st),
    );
    m.insert(
        "minimum_discourse_version".into(),
        safe_string(s.get("minimum_discourse_version"), 500, st),
    );
    m.insert(
        "maximum_discourse_version".into(),
        safe_string(s.get("maximum_discourse_version"), 500, st),
    );
    Value::Object(m)
}

fn error_count(theme: &Map<String, Value>) -> usize {
    let mut c = arr(theme.get("errors"))
        .iter()
        .filter(|e| truthy(e))
        .count();
    c += arr(theme.get("theme_fields"))
        .iter()
        .filter(|f| {
            record(Some(f))
                .and_then(|r| r.get("error"))
                .is_some_and(truthy)
        })
        .count();
    if record(theme.get("remote_theme"))
        .and_then(|r| r.get("last_error_text"))
        .is_some_and(truthy)
    {
        c += 1;
    }
    c
}

fn enabled_of(t: &Map<String, Value>, k: &str) -> Value {
    bool_or_null(coal(&[t.get(&format!("{k}?")), t.get(k)]).as_ref())
}

pub fn slim_theme(payload: &Value) -> Value {
    let t = unwrap_theme(payload);
    let mut st = Trunc::default();
    let mut m = Map::new();
    m.insert("id".into(), value_or_null(t.get("id")));
    m.insert("name".into(), safe_string(t.get("name"), 500, &mut st));
    for k in ["component", "system", "default", "user_selectable"] {
        m.insert(k.into(), bool_or_null(t.get(k)));
    }
    m.insert("enabled".into(), enabled_of(&t, "enabled"));
    m.insert("supported".into(), enabled_of(&t, "supported"));
    m.insert("auto_update".into(), bool_or_null(t.get("auto_update")));
    m.insert("parents".into(), relation_summary(t.get("parent_themes")));
    m.insert("children".into(), relation_summary(t.get("child_themes")));
    m.insert("remote".into(), remote_projection(&t, &mut st));
    m.insert("error_count".into(), json!(error_count(&t)));
    Value::Object(m)
}

pub fn detailed_theme(payload: &Value, include_values: bool) -> Value {
    let t = unwrap_theme(payload);
    let mut st = Trunc::default();
    let remote = remote_projection(&t, &mut st);
    let has_remote = t.get("remote_theme_id").is_some_and(|v| !v.is_null());
    let rt = record(t.get("remote_theme"));
    let is_git = rt.and_then(|r| coal(&[r.get("is_git?"), r.get("is_git")]));
    let fields: Vec<Value> = arr(t.get("theme_fields"))
        .iter()
        .take(500)
        .map(|item| {
            let f = item.as_object().cloned().unwrap_or_default();
            let mut p = Map::new();
            p.insert("name".into(), safe_string(f.get("name"), 500, &mut st));
            p.insert("target".into(), safe_string(f.get("target"), 100, &mut st));
            p.insert("type_id".into(), number_or_null(f.get("type_id")));
            p.insert(
                "path".into(),
                safe_string(f.get("file_path"), 2000, &mut st),
            );
            p.insert("upload_id".into(), value_or_null(f.get("upload_id")));
            p.insert(
                "upload_url".into(),
                safe_string(f.get("url"), 4000, &mut st),
            );
            p.insert(
                "filename".into(),
                safe_string(f.get("filename"), 500, &mut st),
            );
            p.insert("migrated".into(), bool_or_null(f.get("migrated")));
            p.insert(
                "error".into(),
                safe_string(f.get("error"), OUTPUT_TEXT, &mut st),
            );
            if include_values && f.contains_key("value") {
                p.insert(
                    "value".into(),
                    safe_string(f.get("value"), OUTPUT_TEXT, &mut st),
                );
            }
            Value::Object(p)
        })
        .collect();
    let errors: Vec<Value> = arr(t.get("errors"))
        .iter()
        .map(|e| safe_string(Some(e), OUTPUT_TEXT, &mut st))
        .filter(|e| !e.is_null())
        .collect();
    let mut m = Map::new();
    m.insert("id".into(), value_or_null(t.get("id")));
    m.insert("name".into(), safe_string(t.get("name"), 500, &mut st));
    for k in ["component", "system", "default", "user_selectable"] {
        m.insert(k.into(), bool_or_null(t.get(k)));
    }
    m.insert("enabled".into(), enabled_of(&t, "enabled"));
    m.insert("supported".into(), enabled_of(&t, "supported"));
    m.insert("auto_update".into(), bool_or_null(t.get("auto_update")));
    m.insert(
        "color_scheme_id".into(),
        value_or_null(t.get("color_scheme_id")),
    );
    m.insert(
        "dark_color_scheme_id".into(),
        value_or_null(t.get("dark_color_scheme_id")),
    );
    m.insert(
        "color_scheme".into(),
        sanitize(t.get("color_scheme"), &mut st, 0),
    );
    m.insert(
        "only_theme_color_schemes".into(),
        value_or_null(t.get("only_theme_color_schemes")),
    );
    m.insert("creator".into(), sanitize(t.get("user"), &mut st, 0));
    for k in ["created_at", "updated_at", "disabled_at"] {
        m.insert(k.into(), value_or_null(t.get(k)));
    }
    m.insert(
        "disabled_by".into(),
        sanitize(t.get("disabled_by"), &mut st, 0),
    );
    m.insert("parents".into(), relation_summary(t.get("parent_themes")));
    m.insert("children".into(), relation_summary(t.get("child_themes")));
    let remote_last_error = remote.get("last_error").is_some_and(truthy);
    m.insert("remote".into(), remote);
    let source_kind = if !has_remote {
        "local"
    } else if is_git == Some(Value::Bool(true)) {
        "repository"
    } else if is_git == Some(Value::Bool(false)) {
        "archive"
    } else {
        "remote_unknown"
    };
    m.insert("source_kind".into(), json!(source_kind));
    m.insert("field_values_available".into(), json!(!has_remote));
    let editable =
        !(t.get("system") == Some(&Value::Bool(true)) || is_git == Some(Value::Bool(true)));
    m.insert("fields_directly_editable".into(), json!(editable));
    m.insert("settings".into(), sanitize(t.get("settings"), &mut st, 0));
    m.insert(
        "themeable_site_settings".into(),
        sanitize(t.get("themeable_site_settings"), &mut st, 0),
    );
    m.insert(
        "translations".into(),
        sanitize(t.get("translations"), &mut st, 0),
    );
    let healthy =
        errors.is_empty() && !fields.iter().any(|f| truthy(&f["error"])) && !remote_last_error;
    m.insert("fields".into(), Value::Array(fields));
    m.insert("errors".into(), Value::Array(errors));
    m.insert("healthy".into(), json!(healthy));
    m.insert(
        "truncation".into(),
        json!({
            "truncated": st.truncated, "omitted_characters": st.omitted, "included_characters": st.included,
            "per_value_limit": OUTPUT_TEXT, "aggregate_limit": OUTPUT_AGGREGATE,
        }),
    );
    Value::Object(m)
}

fn field_payload(f: &Value) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), nul(get(f, "name")));
    m.insert("target".into(), nul(get(f, "target")));
    if get(f, "operation").and_then(Value::as_str) == Some("delete") {
        m.insert("value".into(), json!(""));
        return Value::Object(m);
    }
    if let Some(v) = f.get("value") {
        m.insert("value".into(), v.clone());
    }
    if let Some(v) = f.get("upload_id") {
        m.insert("upload_id".into(), v.clone());
    }
    if let Some(t) = f
        .get("type")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        let id = match t {
            "html" => Some(0),
            "scss" => Some(1),
            "upload" => Some(2),
            "yaml" => Some(5),
            "javascript" => Some(6),
            "json" => Some(8),
            _ => None,
        };
        m.insert(
            "type_id".into(),
            id.map(|i| json!(i)).unwrap_or(Value::Null),
        );
    }
    Value::Object(m)
}

fn summaries_equal(left: Option<&Value>, right: Option<&Value>) -> Value {
    match (left, right) {
        (None, _) | (_, None) | (Some(Value::Null), _) | (_, Some(Value::Null)) => Value::Null,
        (Some(l), Some(r)) => json!(json_text(l) == json_text(r)),
    }
}

fn redact_err(s: &str) -> String {
    let s = USERINFO.replace_all(s, "${1}[redacted]@");
    utf16_slice(&PRIVATE_KEY.replace_all(&s, "[redacted private key]"), 4000)
}

fn mutation_err(action: &str, e: &anyhow::Error, attempted: bool) -> Out {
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
        let mut d = Map::new();
        d.insert("code".into(), json!(code));
        d.insert("status".into(), json!(h.status));
        if let Some(Value::Array(errs)) = h.body.get("errors") {
            d.insert(
                "errors".into(),
                Value::Array(
                    errs.iter()
                        .filter_map(Value::as_str)
                        .take(20)
                        .map(|s| json!(redact_err(s)))
                        .collect(),
                ),
            );
        }
        if let Some(Value::String(t)) = h.body.get("error_type") {
            d.insert("error_type".into(), json!(redact_err(t)));
        }
        return json_error(format!("{action}: {}", h.message), Some(Value::Object(d)));
    }
    if attempted {
        return json_error(
            format!("{action}: {}", msg(e)),
            Some(json!({
                "code": "outcome_unknown", "outcome_unknown": true,
                "guidance": "Inspect current theme state with discourse_list_themes or discourse_get_theme before retrying.",
            })),
        );
    }
    upstream_error(action, e)
}

fn precondition(message: &str, details: Value) -> Out {
    let mut m = Map::new();
    m.insert("code".into(), json!("precondition_failed"));
    if let Value::Object(d) = details {
        m.extend(d);
    }
    json_error(message, Some(Value::Object(m)))
}

fn theme_write(ctx: &Ctx) -> Option<Out> {
    require_write(&ctx.site, ctx.opts.allow_writes).or_else(|| require_admin(&ctx.site))
}

async fn theme_mutation<F>(base: &str, f: F) -> anyhow::Result<Value>
where
    F: std::future::Future<Output = anyhow::Result<Value>>,
{
    with_rate_limit(&format!("themes:{base}"), 1000, f).await
}

fn validate_repository_url(raw: &str) -> Option<String> {
    if raw.encode_utf16().any(|c| c <= 31 || c == 127) {
        return Some("Repository URL must not contain control characters".into());
    }
    let v = raw.trim();
    if v.is_empty() {
        return Some("Repository URL must not be empty".into());
    }
    if Regex::new(r"^[^@\s]+@[^:\s]+:.+$").unwrap().is_match(v) {
        return None;
    }
    let scheme = Regex::new(r"(?i)^([a-z][a-z0-9+.-]*):")
        .unwrap()
        .captures(v)
        .map(|c| c[1].to_lowercase());
    match &scheme {
        Some(s) if ["http", "https", "ssh", "git"].contains(&s.as_str()) => {}
        Some(s) => return Some(format!("Unsupported repository URL scheme: {s}")),
        None => return Some("Repository URL must be an HTTP(S), SSH, Git, or scp-like URL".into()),
    }
    match url::Url::parse(v) {
        Ok(u) => {
            if u.host_str().is_none_or(str::is_empty) {
                return Some("Repository URL must include a host".into());
            }
            if u.password().is_some_and(|p| !p.is_empty()) {
                return Some("Repository URLs must not embed credentials".into());
            }
            None
        }
        Err(_) => Some("Repository URL is malformed".into()),
    }
}

pub async fn list_themes(ctx: &Ctx, a: &Args) -> R {
    let kind = a.str("kind").unwrap_or("all").to_string();
    let include_system = a.bool("include_system").unwrap_or(true);
    let limit = a.i64("limit").unwrap_or(100).max(0) as usize;
    let offset = a.i64("offset").unwrap_or(0).max(0) as usize;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let response = client.get("/admin/themes.json").await?;
        let needle = a.str("query").map(|q| q.to_lowercase()).filter(|q| !q.is_empty());
        let visible: Vec<Value> = arr(get(&response, "themes"))
            .iter()
            .map(slim_theme)
            .filter(|t| {
                if kind == "theme" && t["component"] != json!(false) {
                    return false;
                }
                if kind == "component" && t["component"] != json!(true) {
                    return false;
                }
                if !include_system && t["system"] == json!(true) {
                    return false;
                }
                if let Some(n) = &needle {
                    let name = coal_nn(&[t.get("name")]).map(|v| js_string(&v)).unwrap_or_default().to_lowercase();
                    if !name.contains(n.as_str()) {
                        return false;
                    }
                }
                true
            })
            .collect();
        let themes: Vec<Value> = visible.iter().skip(offset).take(limit).cloned().collect();
        let n = themes.len();
        Ok(json_response(json!({
            "themes": themes,
            "meta": { "total_visible": visible.len(), "offset": offset, "limit": limit, "returned": n, "has_more": offset + n < visible.len(), "pagination": "local" },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list themes", &e)))
}

pub async fn get_theme(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("theme_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(detailed_theme(
            &client.get(&format!("/admin/themes/{id}.json")).await?,
            a.flag("include_field_values"),
        )))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to get theme", &e)))
}

fn field_chars(fields: &[Value]) -> usize {
    fields
        .iter()
        .map(|f| {
            f.get("value")
                .and_then(Value::as_str)
                .map(utf16_len)
                .unwrap_or(0)
        })
        .sum()
}

pub async fn create_theme(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let component = a.flag("component");
        if component && (a.raw("set_default").is_some() || a.raw("user_selectable").is_some() || a.raw("color_scheme_id").is_some()) {
            return Ok(json_error(
                "Components cannot be default, user-selectable, or own a color scheme",
                Some(json!({ "code": "invalid_parameters" })),
            ));
        }
        let fields = a.array("fields").cloned();
        if fields.as_ref().is_some_and(|f| !f.is_empty()) && a.bool("confirm_code_execution") != Some(true) {
            return Ok(json_error("confirm_code_execution=true is required when creating fields", None));
        }
        if a.bool("set_default") == Some(true) && a.bool("confirm_set_default") != Some(true) {
            return Ok(json_error("confirm_set_default=true is required to change the default theme", None));
        }
        if fields.as_ref().map(|f| field_chars(f)).unwrap_or(0) > AGGREGATE_FIELDS {
            return Ok(json_error(format!("Aggregate theme field content exceeds {AGGREGATE_FIELDS} characters"), None));
        }
        let mut theme = Map::new();
        theme.insert("name".into(), json!(a.str("name").unwrap_or_default()));
        theme.insert("component".into(), json!(component));
        if let Some(v) = a.raw("user_selectable") {
            theme.insert("user_selectable".into(), v.clone());
        }
        if let Some(v) = a.raw("color_scheme_id") {
            theme.insert("color_scheme_id".into(), v.clone());
        }
        if let Some(v) = a.raw("set_default") {
            theme.insert("default".into(), v.clone());
        }
        if let Some(f) = &fields {
            theme.insert("theme_fields".into(), Value::Array(f.iter().map(field_payload).collect()));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let response = theme_mutation(&base, client.post_no_retry("/admin/themes.json", json!({ "theme": theme }))).await?;
        let raw = unwrap_theme(&response);
        let default_applied = match a.raw("set_default") {
            None => Value::Null,
            Some(sd) => json!(raw.get("default") == Some(sd)),
        };
        Ok(json_response(json!({
            "created": true, "default_applied": default_applied, "theme": detailed_theme(&response, false), "code_safety_validated": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to create theme", &e, true)))
}

fn archive_mime(filename: &str) -> Option<&'static str> {
    let l = filename.to_lowercase();
    if l.ends_with(".zip") {
        Some("application/zip")
    } else if l.ends_with(".tar.gz") || l.ends_with(".tgz") || l.ends_with(".gz") {
        Some("application/gzip")
    } else {
        None
    }
}

pub async fn install_theme(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let source = a.get("source").cloned().unwrap_or(json!({}));
        let kind = get(&source, "kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let force = kind == "repository" && get(&source, "force_placeholder") == Some(&json!(true));
        let replace_id = get(&source, "replace_theme_id")
            .filter(|v| !v.is_null())
            .cloned();
        let run_migrations = get(&source, "run_migrations")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if force && a.bool("confirm_force_placeholder") != Some(true) {
            return Ok(json_error(
                "confirm_force_placeholder=true is required when force_placeholder is requested",
                None,
            ));
        }
        if kind == "archive"
            && replace_id.as_ref().is_some_and(truthy)
            && a.bool("confirm_replace") != Some(true)
        {
            return Ok(json_error(
                "confirm_replace=true is required when replacing a theme",
                None,
            ));
        }
        if kind == "archive" && run_migrations && a.bool("confirm_run_migrations") != Some(true) {
            return Ok(json_error(
                "confirm_run_migrations=true is required when archive migrations will run",
                None,
            ));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let response = if kind == "repository" {
            let remote = get(&source, "remote_url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(err) = validate_repository_url(remote) {
                return Ok(json_error(
                    err,
                    Some(json!({ "code": "invalid_parameters" })),
                ));
            }
            let mut payload = Map::new();
            payload.insert("remote".into(), json!(remote.trim()));
            if let Some(b) = get(&source, "branch").filter(|v| !v.is_null()) {
                payload.insert("branch".into(), b.clone());
            }
            if force {
                payload.insert("force".into(), json!(true));
            }
            attempted = true;
            theme_mutation(
                &base,
                client.post_no_retry("/admin/themes/import.json", Value::Object(payload)),
            )
            .await?
        } else {
            let (data, filename) = if let Some(ad) = get(&source, "archive_data") {
                let filename = basename(
                    get(ad, "filename")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                let data = crate::safe_file::decode_base64(
                    get(ad, "base64")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    ARCHIVE,
                )?;
                (data, filename)
            } else {
                let p = get(&source, "archive_path")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let f = crate::safe_file::read_allowed_local_file(
                    p,
                    ctx.opts.allowed_upload_paths.as_deref(),
                    ARCHIVE as u64,
                )?;
                (f.data, basename(&f.path.to_string_lossy()))
            };
            let Some(mime) = archive_mime(&filename) else {
                return Ok(json_error(
                    "Theme archives must use a supported .zip, .gz, .tgz, or .tar.gz filename",
                    None,
                ));
            };
            let part = reqwest::multipart::Part::bytes(data)
                .file_name(filename.clone())
                .mime_str(mime)?;
            let mut form = reqwest::multipart::Form::new().part("theme", part);
            if let Some(id) = &replace_id {
                form = form.text("theme_id", js_string(id));
            }
            let mode = get(&source, "component_update_mode")
                .and_then(Value::as_str)
                .unwrap_or("add_missing");
            form = form.text(
                "components",
                if mode == "add_missing" {
                    "add".to_string()
                } else {
                    mode.to_string()
                },
            );
            if !run_migrations {
                form = form.text("skip_migrations", "true");
            }
            attempted = true;
            theme_mutation(
                &base,
                client.post_multipart("/admin/themes/import.json", form, Some(201)),
            )
            .await?
        };
        let raw = unwrap_theme(&response);
        let placeholder = if force {
            if record(raw.get("remote_theme"))
                .and_then(|r| r.get("last_error_text"))
                .is_some_and(truthy)
            {
                json!(true)
            } else {
                Value::Null
            }
        } else {
            json!(false)
        };
        let remote_attached = match raw.get("remote_theme_id") {
            None => Value::Null,
            Some(v) => json!(!v.is_null()),
        };
        Ok(json_response(json!({
            "source": kind, "created_or_replaced": true, "force_fallback_requested": force,
            "placeholder_created": placeholder, "remote_attached": remote_attached,
            "theme": detailed_theme(&response, false), "code_safety_validated": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to install theme", &e, attempted)))
}

const MUTATION_KEYS: &[&str] = &[
    "name",
    "color_scheme_id",
    "dark_color_scheme_id",
    "user_selectable",
    "auto_update",
    "enabled",
    "parent_theme_ids",
    "child_theme_ids",
    "set_default",
];

fn relation_ids(t: &Map<String, Value>, key: &str) -> Option<Value> {
    t.get(key).and_then(Value::as_array).map(|rows| {
        Value::Array(
            rows.iter()
                .filter_map(|r| get(r, "id"))
                .filter(|v| v.is_number())
                .cloned()
                .collect(),
        )
    })
}

pub async fn update_theme(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let keys: Vec<&str> = MUTATION_KEYS.iter().filter(|k| a.raw(k).is_some()).cloned().collect();
        if keys.is_empty() {
            return Ok(json_error("At least one metadata mutation is required", None));
        }
        if a.raw("set_default").is_some() && a.bool("confirm_default_change") != Some(true) {
            return Ok(json_error("confirm_default_change=true is required when setting or clearing the default", None));
        }
        if (a.raw("parent_theme_ids").is_some() || a.raw("child_theme_ids").is_some()) && a.bool("confirm_component_graph_replace") != Some(true) {
            return Ok(json_error(
                "confirm_component_graph_replace=true is required because relationship arrays are complete replacements",
                None,
            ));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let before_resp = client.get(&format!("/admin/themes/{id}.json")).await?;
        let before = unwrap_theme(&before_resp);
        if let Some(exp) = a.raw("expected_name") {
            if before.get("name") != Some(exp) {
                return Ok(precondition(
                    "Theme name does not match expected_name",
                    json!({ "expected": exp, "actual": coal_or(&[before.get("name")], Value::Null) }),
                ));
            }
        }
        let component = before.get("component").and_then(Value::as_bool);
        let has = |k: &str| a.raw(k).is_some();
        if component == Some(true)
            && (has("set_default") || has("user_selectable") || has("color_scheme_id") || has("dark_color_scheme_id") || has("child_theme_ids"))
        {
            return Ok(json_error("Components cannot be default, user-selectable, own color schemes, or have child components", None));
        }
        if component == Some(false) && (has("enabled") || has("parent_theme_ids")) {
            return Ok(json_error("enabled and parent_theme_ids are component-only inputs", None));
        }
        if before.get("system") == Some(&Value::Bool(true)) || id < 0 {
            let allowed = ["color_scheme_id", "dark_color_scheme_id", "user_selectable", "child_theme_ids", "set_default"];
            let forbidden: Vec<&str> = keys.iter().filter(|k| !allowed.contains(k)).cloned().collect();
            if !forbidden.is_empty() {
                return Ok(json_error(
                    format!("System themes cannot update: {}", forbidden.join(", ")),
                    Some(json!({ "code": "invalid_parameters" })),
                ));
            }
        }
        let mut theme = Map::new();
        for k in &keys {
            theme.insert(if *k == "set_default" { "default".into() } else { k.to_string() }, a.raw(k).cloned().unwrap());
        }
        attempted = true;
        let response = theme_mutation(&base, client.put(&format!("/admin/themes/{id}.json"), json!({ "theme": theme }))).await?;
        let after = unwrap_theme(&response);
        let mut applied = Map::new();
        for k in &keys {
            let actual = match *k {
                "set_default" => after.get("default").cloned(),
                "parent_theme_ids" => relation_ids(&after, "parent_themes"),
                "child_theme_ids" => relation_ids(&after, "child_themes"),
                other => after.get(other).cloned(),
            };
            applied.insert(k.to_string(), summaries_equal(actual.as_ref(), a.raw(k)));
        }
        Ok(json_response(json!({ "updated": true, "before": slim_theme(&before_resp), "after": slim_theme(&response), "applied": applied })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to update theme metadata", &e, attempted)))
}

pub async fn update_theme_fields(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let fields = a.array("fields").cloned().unwrap_or_default();
        if field_chars(&fields) > AGGREGATE_FIELDS {
            return Ok(json_error(format!("Aggregate theme field content exceeds {AGGREGATE_FIELDS} characters"), None));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let before = unwrap_theme(&client.get(&format!("/admin/themes/{id}.json")).await?);
        let expected = a.str("expected_theme_name").unwrap_or_default();
        if before.get("name") != Some(&json!(expected)) {
            return Ok(precondition(
                "Theme name does not match expected_theme_name",
                json!({ "expected": expected, "actual": coal_or(&[before.get("name")], Value::Null) }),
            ));
        }
        if before.get("system") == Some(&Value::Bool(true)) || id < 0 {
            return Ok(json_error("System theme fields cannot be edited", None));
        }
        if let Some(r) = before.get("remote_theme") {
            if get(r, "is_git?") == Some(&json!(true)) || get(r, "is_git") == Some(&json!(true)) {
                return Ok(json_error("Git-backed theme fields cannot be edited directly; use discourse_sync_remote_theme", None));
            }
        }
        attempted = true;
        let payload = json!({ "theme": { "theme_fields": fields.iter().map(field_payload).collect::<Vec<_>>() } });
        let response = theme_mutation(&base, client.put(&format!("/admin/themes/{id}.json"), payload)).await?;
        let projected = detailed_theme(&response, false);
        let changed: Vec<Value> = fields
            .iter()
            .map(|f| {
                json!({
                    "target": nul(get(f, "target")), "name": nul(get(f, "name")),
                    "operation": coal_or(&[get(f, "operation")], json!("replace")),
                })
            })
            .collect();
        Ok(json_response(json!({
            "saved": true, "healthy": projected["healthy"], "changed_fields": changed, "theme": projected, "code_safety_validated": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to update theme fields", &e, attempted)))
}

fn setting_name(row: &Value) -> Value {
    coal_or(&[get(row, "setting"), get(row, "name")], Value::Null)
}

fn encode_value(ty: Option<&Value>, value: &Value) -> anyhow::Result<Value> {
    if value.is_null() {
        anyhow::bail!("JSON null is not a valid setting value; use operation=revert");
    }
    let t = ty.and_then(Value::as_str);
    if t == Some("bool") || t == Some("boolean") {
        let Value::Bool(b) = value else {
            anyhow::bail!("This setting requires a boolean value")
        };
        return Ok(json!(if *b { "true" } else { "false" }));
    }
    if t == Some("objects") {
        if !value.is_object() && !value.is_array() {
            anyhow::bail!("This objects setting requires an object or array value");
        }
        return Ok(json!(json_text(value)));
    }
    Ok(value.clone())
}

pub async fn update_theme_setting(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let name = a.str("name").unwrap_or_default().to_string();
    let op = a.str("operation").unwrap_or("set").to_string();
    let value = a.raw("value").cloned();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        if op == "set" && value.is_none() {
            return Ok(json_error("value is required for set", None));
        }
        if op == "revert" && value.is_some() {
            return Ok(json_error("value is forbidden for revert", None));
        }
        if op == "revert" && a.bool("confirm_revert") != Some(true) {
            return Ok(json_error(
                "confirm_revert=true is required to revert a theme setting",
                None,
            ));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let detail = unwrap_theme(&client.get(&format!("/admin/themes/{id}.json")).await?);
        if detail.get("system") == Some(&Value::Bool(true)) || id < 0 {
            return Ok(json_error("System theme settings cannot be changed", None));
        }
        let settings = arr(detail.get("settings"));
        let Some(def) = settings.iter().find(|r| setting_name(r) == json!(name)) else {
            let available: Vec<Value> = settings
                .iter()
                .map(setting_name)
                .filter(truthy)
                .take(100)
                .collect();
            return Ok(json_error(
                format!("Theme does not declare setting '{name}'"),
                Some(json!({ "code": "invalid_parameters", "available_settings": available })),
            ));
        };
        let previous = def.get("value").cloned();
        if let Some(exp) = a.raw("expected_current_value") {
            if !truthy(&summaries_equal(previous.as_ref(), Some(exp))) {
                let mut d = Map::new();
                d.insert("setting".into(), json!(name));
                d.insert("expected".into(), exp.clone());
                insert_some(&mut d, "actual", previous.clone());
                return Ok(precondition(
                    "Theme setting value does not match expected_current_value",
                    Value::Object(d),
                ));
            }
        }
        let mut payload = Map::new();
        payload.insert("name".into(), json!(name));
        if op == "set" {
            payload.insert(
                "value".into(),
                encode_value(def.get("type"), value.as_ref().unwrap())?,
            );
        }
        attempted = true;
        let response = theme_mutation(
            &base,
            client.put(
                &format!("/admin/themes/{id}/setting.json"),
                Value::Object(payload),
            ),
        )
        .await?;
        let returned = if response.is_object() || response.is_array() {
            get(&response, &name).cloned()
        } else {
            None
        };
        let expected = if op == "set" { value.clone() } else { None };
        Ok(json_response(json!({
            "setting": name, "operation": op,
            "previous_value": coal_or(&[previous.as_ref()], Value::Null),
            "value": coal_or(&[returned.as_ref()], Value::Null),
            "applied": summaries_equal(returned.as_ref(), expected.as_ref()),
            "setting_type": coal_or(&[def.get("type")], Value::Null),
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        if !attempted {
            json_error(msg(&e), Some(json!({ "code": "invalid_parameters" })))
        } else {
            mutation_err("Failed to update theme setting", &e, attempted)
        }
    }))
}

fn translation_map(payload: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    for row in arr(get(payload, "translations")) {
        if let Some(k) = get(row, "key").and_then(Value::as_str) {
            m.insert(
                k.to_string(),
                row.get("value").cloned().unwrap_or(Value::Null),
            );
        }
    }
    m
}

pub async fn update_theme_translations(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let locale = a.str("locale").unwrap_or_default().to_string();
    let translations = a
        .get("translations")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let theme = unwrap_theme(&client.get(&format!("/admin/themes/{id}.json")).await?);
        let expected = a.str("expected_theme_name").unwrap_or_default();
        if theme.get("name") != Some(&json!(expected)) {
            return Ok(precondition(
                "Theme name does not match expected_theme_name",
                json!({ "expected": expected, "actual": coal_or(&[theme.get("name")], Value::Null) }),
            ));
        }
        let current = client.get(&format!("/admin/themes/{id}/translations/{}.json", encode_component(&locale))).await?;
        let before_all = translation_map(&current);
        let keys: Vec<String> = translations.keys().cloned().collect();
        let unknown: Vec<&String> = keys.iter().filter(|k| !before_all.contains_key(*k)).collect();
        if !unknown.is_empty() {
            return Ok(json_error(
                "Translations contain keys not declared by the theme",
                Some(json!({ "code": "invalid_parameters", "unknown_keys": unknown })),
            ));
        }
        attempted = true;
        let response = theme_mutation(
            &base,
            client.put(&format!("/admin/themes/{id}.json"), json!({ "theme": { "locale": locale, "translations": translations } })),
        )
        .await?;
        let rmap = translation_map(&Value::Object(unwrap_theme(&response)));
        let mut before = Map::new();
        let mut after = Map::new();
        let mut applied = Map::new();
        for k in &keys {
            before.insert(k.clone(), coal_or(&[before_all.get(k)], Value::Null));
            after.insert(k.clone(), rmap.get(k).cloned().unwrap_or(Value::Null));
            applied.insert(k.clone(), match rmap.get(k) {
                Some(v) => json!(Some(v) == translations.get(k)),
                None => Value::Null,
            });
        }
        let mut out = Map::new();
        out.insert("updated".into(), json!(true));
        out.insert("locale".into(), json!(locale));
        out.insert("before".into(), Value::Object(before));
        out.insert("after".into(), Value::Object(after));
        out.insert("applied".into(), Value::Object(applied));
        let mut v = Value::Object(out);
        js_key_order(&mut v);
        Ok(json_response(v))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to update theme translations", &e, attempted)))
}

pub async fn sync_remote_theme(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let action = a.str("action").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        if action == "update"
            && (a.bool("confirm_external_code") != Some(true)
                || a.bool("confirm_run_migrations") != Some(true))
        {
            return Ok(json_error(
                "Remote update requires confirm_external_code=true and confirm_run_migrations=true",
                None,
            ));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let before_resp = client.get(&format!("/admin/themes/{id}.json")).await?;
        let before_theme = unwrap_theme(&before_resp);
        let before = before_theme
            .get("remote_theme")
            .filter(|v| v.is_object() || v.is_array())
            .cloned();
        let Some(before) = before.filter(|b| {
            get(b, "is_git?") == Some(&json!(true)) || get(b, "is_git") == Some(&json!(true))
        }) else {
            return Ok(json_error("Theme is not backed by a Git repository", None));
        };
        if let Some(exp) = a.raw("expected_remote_url") {
            if get(&before, "remote_url") != Some(exp) {
                return Ok(precondition(
                    "Remote URL does not match expected_remote_url",
                    json!({}),
                ));
            }
        }
        let key = if action == "check" {
            "remote_check"
        } else {
            "remote_update"
        };
        attempted = true;
        let response = theme_mutation(
            &base,
            client.put_no_retry(
                &format!("/admin/themes/{id}.json"),
                json!({ "theme": { key: true } }),
            ),
        )
        .await?;
        let after_theme = unwrap_theme(&response);
        let after = after_theme
            .get("remote_theme")
            .filter(|v| v.is_object() || v.is_array())
            .cloned();
        let check = after.as_ref().is_some_and(|af| {
            [
                "remote_version",
                "commits_behind",
                "remote_updated_at",
                "last_error_text",
            ]
            .iter()
            .any(|f| af.get(*f) != before.get(*f))
        });
        let update = after.as_ref().is_some_and(|af| {
            af.get("local_version") != before.get("local_version")
                || (before.get("local_version") != before.get("remote_version")
                    && af.get("local_version") == af.get("remote_version"))
        });
        let detailed_after = detailed_theme(&response, false);
        Ok(json_response(json!({
            "action": action,
            "checked": if action == "check" && check { json!(true) } else { Value::Null },
            "updated": if action == "update" && update { json!(true) } else { Value::Null },
            "before": detailed_theme(&before_resp, false)["remote"],
            "after": detailed_after["remote"],
            "theme": detailed_after,
            "code_safety_validated": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to sync remote theme", &e, attempted)))
}

fn asset_mime(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "css" => "text/css",
        "js" => "text/javascript",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

pub async fn upload_theme_asset(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let data_arg = a.raw("file_data");
        let path_arg = a.raw("file_path");
        if data_arg.is_none() == path_arg.is_none() {
            return Ok(json_error("Provide exactly one of file_data or file_path", None));
        }
        if data_arg.is_some() && a.str("filename").is_none_or(|f| f.is_empty()) {
            return Ok(json_error("filename is required with file_data", None));
        }
        let (data, filename) = if let Some(d) = data_arg {
            (crate::safe_file::decode_base64(d.as_str().unwrap_or_default(), ASSET)?, basename(a.str("filename").unwrap_or_default()))
        } else {
            let f = crate::safe_file::read_allowed_local_file(
                path_arg.and_then(Value::as_str).unwrap_or_default(),
                ctx.opts.allowed_upload_paths.as_deref(),
                ASSET as u64,
            )?;
            (f.data, basename(&f.path.to_string_lossy()))
        };
        let size = data.len();
        let part = reqwest::multipart::Part::bytes(data).file_name(filename.clone()).mime_str(asset_mime(&filename))?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let (base, client) = ctx.site.ensure_selected()?;
        attempted = true;
        let response = theme_mutation(&base, client.post_multipart("/admin/themes/upload_asset.json", form, Some(201))).await?;
        let uid = get(&response, "upload_id");
        if !(is_integer(uid) && num(uid).unwrap_or(0.0) > 0.0) {
            return Ok(json_error("Theme asset upload returned no valid upload_id", Some(json!({ "code": "invalid_upstream_response" }))));
        }
        Ok(json_response(json!({
            "upload_id": uid, "filename": filename, "size": size, "attached": false,
            "warning": "The asset is not attached to a theme until a later theme field update succeeds.",
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to upload theme asset", &e, attempted)))
}

pub async fn delete_theme(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let id = a.i64("theme_id").unwrap_or(0);
    let expected = a.str("expected_theme_name").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = theme_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let current = unwrap_theme(&client.get(&format!("/admin/themes/{id}.json")).await?);
        if current.get("name") != Some(&json!(expected)) {
            return Ok(precondition(
                "Theme name does not match expected_theme_name",
                json!({ "expected": expected, "actual": coal_or(&[current.get("name")], Value::Null) }),
            ));
        }
        let negative = current.get("id").and_then(Value::as_f64).is_some_and(|i| i < 0.0);
        if current.get("system") == Some(&Value::Bool(true)) || negative {
            return Ok(json_error("System themes cannot be deleted", None));
        }
        if current.get("default") == Some(&Value::Bool(true)) {
            return Ok(json_error("The current default theme cannot be deleted; change the default first", None));
        }
        attempted = true;
        theme_mutation(&base, client.delete_no_retry(&format!("/admin/themes/{id}.json"), None)).await?;
        Ok(json_response(json!({ "deleted": true, "theme_id": id, "name": expected })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_err("Failed to delete theme", &e, attempted)))
}
