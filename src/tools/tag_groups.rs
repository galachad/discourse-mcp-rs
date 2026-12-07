//! Tag-group tools (tools/builtin/tag_groups/*).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::args::Args;
use crate::ctx::Ctx;
use crate::directories::{TraversalOptions, fetch_all_groups};
use crate::http::{HttpClient, http_error};
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

/// A zod-style validation failure on upstream data (handlers render it via zodError).
#[derive(Debug)]
pub struct ZodErr(pub Vec<(Vec<String>, Value)>);

impl std::fmt::Display for ZodErr {
    /// zod v4 `ZodError.message`: the issues as pretty JSON.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let issues: Vec<Value> = self.0.iter().map(|(_, i)| i.clone()).collect();
        write!(f, "{}", js_pretty(&Value::Array(issues)))
    }
}
impl std::error::Error for ZodErr {}

fn js_pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn zod_out(z: &ZodErr) -> Out {
    validation_issues(
        z.0.iter()
            .map(|(p, i)| {
                (
                    p.join("."),
                    i["message"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
    )
}

fn type_of(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

fn path_val(path: &[String]) -> Value {
    Value::Array(
        path.iter()
            .map(|s| s.parse::<u64>().map(|n| json!(n)).unwrap_or(json!(s)))
            .collect(),
    )
}

fn invalid_type(expected: &str, got: Option<&Value>, path: Vec<String>) -> (Vec<String>, Value) {
    let msg = if expected == "int" {
        "Invalid input: expected int, received number".to_string()
    } else {
        format!(
            "Invalid input: expected {expected}, received {}",
            type_of(got)
        )
    };
    let issue = json!({ "expected": if expected == "int" { "int" } else { expected }, "code": "invalid_type", "path": path_val(&path), "message": msg });
    (path, issue)
}

fn too_small(origin: &str, min: i64, inclusive: bool, path: Vec<String>) -> (Vec<String>, Value) {
    let msg = match origin {
        "string" => format!("Too small: expected string to have >={min} characters"),
        _ => format!(
            "Too small: expected number to be {}{min}",
            if inclusive { ">=" } else { ">" }
        ),
    };
    let issue = json!({ "origin": origin, "code": "too_small", "minimum": min, "inclusive": inclusive, "path": path_val(&path), "message": msg });
    (path, issue)
}

fn check_pos_int(v: Option<&Value>, path: &str, out: &mut Vec<(Vec<String>, Value)>) {
    let p = vec![path.to_string()];
    match v.and_then(Value::as_f64) {
        None => out.push(invalid_type("number", v, p)),
        Some(f) if f.fract() != 0.0 => out.push(invalid_type("int", v, p)),
        Some(f) if f <= 0.0 => out.push(too_small("number", 0, false, p)),
        _ => {}
    }
}

fn check_nonempty_str(v: Option<&Value>, path: &str, out: &mut Vec<(Vec<String>, Value)>) {
    let p = vec![path.to_string()];
    match v.and_then(Value::as_str) {
        None => out.push(invalid_type("string", v, p)),
        Some("") => out.push(too_small("string", 1, true, p)),
        _ => {}
    }
}

/// tagRecordSchema.parse() projected to {id, name, slug}.
fn normalize_tag(raw: &Value) -> anyhow::Result<Value> {
    let mut issues = Vec::new();
    if !raw.is_object() {
        issues.push(invalid_type("object", Some(raw), vec![]));
        return Err(ZodErr(issues).into());
    }
    check_pos_int(get(raw, "id"), "id", &mut issues);
    check_nonempty_str(get(raw, "name"), "name", &mut issues);
    check_nonempty_str(get(raw, "slug"), "slug", &mut issues);
    if !issues.is_empty() {
        return Err(ZodErr(issues).into());
    }
    Ok(json!({ "id": raw["id"], "name": raw["name"], "slug": raw["slug"] }))
}

fn normalize_permissions(raw: Option<&Value>) -> anyhow::Result<Vec<(i64, &'static str)>> {
    let Some(Value::Object(m)) = raw else {
        anyhow::bail!("Malformed tag-group permissions: expected a numeric-keyed upstream map");
    };
    let re = regex::Regex::new(r"^(0|[1-9]\d*)$").unwrap();
    let mut out = Vec::new();
    for (k, v) in m {
        let p = v.as_f64();
        if !re.is_match(k) || (p != Some(1.0) && p != Some(3.0)) {
            anyhow::bail!("Malformed tag-group permissions: expected group IDs with values 1 or 3");
        }
        out.push((
            k.parse::<i64>().unwrap_or(i64::MAX),
            if p == Some(1.0) { "full" } else { "readonly" },
        ));
    }
    out.sort_by_key(|p| p.0);
    if out.is_empty() {
        let issue = json!({ "origin": "array", "code": "too_small", "minimum": 1, "inclusive": true, "path": [], "message": "permissions must contain at least one complete group policy" });
        return Err(ZodErr(vec![(vec![], issue)]).into());
    }
    Ok(out)
}

fn perms_value(p: &[(i64, &str)]) -> Value {
    Value::Array(
        p.iter()
            .map(|(g, a)| json!({ "group_id": g, "access": a }))
            .collect(),
    )
}

fn perms_of(v: &Value) -> Vec<(i64, String)> {
    arr(Some(v))
        .iter()
        .map(|p| {
            (
                p["group_id"].as_i64().unwrap_or(0),
                p["access"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

fn state_hash(
    name: Option<&Value>,
    tags: &Value,
    parent: &Value,
    one_per_topic: Option<&Value>,
    perms: &[(i64, String)],
) -> anyhow::Result<String> {
    let tag_ids: Vec<Value> = match tags {
        Value::Array(t) => t.iter().map(|x| x["id"].clone()).collect(),
        Value::Null => anyhow::bail!("Cannot read properties of null (reading 'map')"),
        _ => anyhow::bail!("group.tags.map is not a function"),
    };
    let mut sorted = perms.to_vec();
    sorted.sort_by_key(|p| p.0);
    let mut m = Map::new();
    if let Some(n) = name {
        m.insert("name".into(), n.clone());
    }
    m.insert("tag_ids".into(), Value::Array(tag_ids));
    m.insert(
        "parent_tag_id".into(),
        if parent.is_null() {
            Value::Null
        } else {
            coal_or(&[get(parent, "id")], Value::Null)
        },
    );
    if let Some(o) = one_per_topic {
        m.insert("one_per_topic".into(), o.clone());
    }
    m.insert(
        "permissions".into(),
        Value::Array(
            sorted
                .iter()
                .map(|(g, a)| json!([g, if a == "full" { 1 } else { 3 }]))
                .collect(),
        ),
    );
    Ok(Sha256::digest(json_text(&Value::Object(m)).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// normalizeTagGroup().
fn normalize_tag_group(raw: Option<&Value>) -> anyhow::Result<Value> {
    let src = raw.cloned().unwrap_or(Value::Null);
    let tags = match get(&src, "tags") {
        Some(Value::Array(t)) => Value::Array(
            t.iter()
                .map(normalize_tag)
                .collect::<anyhow::Result<Vec<_>>>()?,
        ),
        other => other.cloned().unwrap_or(Value::Null),
    };
    let tags_missing = get(&src, "tags").is_none();
    let parent_src = match get(&src, "parent_tag") {
        Some(Value::Array(a)) => a.first().cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let parent = if parent_src.is_null() {
        Value::Null
    } else {
        normalize_tag(&parent_src)?
    };
    let perms = normalize_permissions(get(&src, "permissions"))?;
    let perms_s: Vec<(i64, String)> = perms.iter().map(|(g, a)| (*g, a.to_string())).collect();
    if tags_missing {
        anyhow::bail!("Cannot read properties of undefined (reading 'map')");
    }
    let hash = state_hash(
        get(&src, "name"),
        &tags,
        &parent,
        get(&src, "one_per_topic"),
        &perms_s,
    )?;
    let mut issues = Vec::new();
    check_pos_int(get(&src, "id"), "id", &mut issues);
    check_nonempty_str(get(&src, "name"), "name", &mut issues);
    if !tags.is_array() {
        issues.push(invalid_type("array", Some(&tags), vec!["tags".into()]));
    }
    if !get(&src, "one_per_topic").is_some_and(Value::is_boolean) {
        issues.push(invalid_type(
            "boolean",
            get(&src, "one_per_topic"),
            vec!["one_per_topic".into()],
        ));
    }
    if !issues.is_empty() {
        return Err(ZodErr(issues).into());
    }
    Ok(json!({
        "id": src["id"], "name": src["name"], "tags": tags, "parent_tag": parent,
        "one_per_topic": src["one_per_topic"], "permissions": perms_value(&perms), "state_hash": hash,
    }))
}

async fn get_tag_group(client: &HttpClient, id: i64) -> anyhow::Result<Value> {
    let body = client.get(&format!("/tag_groups/{id}.json")).await?;
    normalize_tag_group(get(&body, "tag_group"))
}

/// Approximates `String.prototype.localeCompare` ordering.
fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

async fn list_tag_groups_raw(client: &HttpClient) -> anyhow::Result<Vec<Value>> {
    let body = client.get("/tag_groups.json").await?;
    let Some(rows) = get(&body, "tag_groups").and_then(Value::as_array) else {
        anyhow::bail!("Malformed tag-group list response");
    };
    let mut out = rows
        .iter()
        .map(|r| normalize_tag_group(Some(r)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    out.sort_by(|l, r| {
        locale_cmp(
            l["name"].as_str().unwrap_or_default(),
            r["name"].as_str().unwrap_or_default(),
        )
    });
    Ok(out)
}

async fn mutation<F>(base: &str, f: F) -> anyhow::Result<Value>
where
    F: std::future::Future<Output = anyhow::Result<Value>>,
{
    with_rate_limit(&format!("tag-groups:{base}"), 1000, f).await
}

fn outcome_unknown(action: &str, id: i64, message: &str) -> Out {
    json_error(
        format!(
            "{action}: mutation may have been dispatched but authoritative post-state could not be proven; do not retry blindly"
        ),
        Some(
            json!({ "code": "outcome_unknown", "id": id, "detail": utf16_slice(message, 300), "retryable": false }),
        ),
    )
}

fn conflict(id: i64, current: &Value) -> Out {
    json_error(
        "Tag group changed since the supplied expected_state_hash; fetch fresh state and review before retrying",
        Some(
            json!({ "code": "state_conflict", "id": id, "current_state_hash": current["state_hash"], "retryable": false }),
        ),
    )
}

fn tag_group_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(z) = e.downcast_ref::<ZodErr>() {
        return zod_out(z);
    }
    if let Some(h) = http_error(e) {
        let code = match h.status {
            401 => "authentication_required",
            403 => "insufficient_permission_or_tagging_disabled",
            404 => "not_staff_hidden_or_not_found",
            422 => "invalid_parameters",
            429 => "rate_limited",
            _ => "upstream_error",
        };
        let mut d = Map::new();
        d.insert("code".into(), json!(code));
        d.insert("status".into(), json!(h.status));
        if h.status == 429 {
            d.insert("retryable".into(), json!(true));
        }
        if h.status == 403 {
            d.insert(
                "possible_causes".into(),
                json!([
                    "tagging is disabled for writes",
                    "credential lacks staff or scoped API-key authority"
                ]),
            );
            if action.to_lowercase().contains("delete") {
                d.insert(
                    "scoped_api_key_limitation".into(),
                    json!("The Discourse scoped tag_groups action map may not permit delete"),
                );
            }
        }
        return json_error(format!("{action}: {}", h.message), Some(Value::Object(d)));
    }
    json_error(
        format!("{action}: {}", msg(e)),
        Some(json!({ "code": "request_failed" })),
    )
}

fn tag_write(ctx: &Ctx) -> Option<Out> {
    require_write(&ctx.site, ctx.opts.allow_writes).or_else(|| require_admin(&ctx.site))
}

fn folded(s: &str) -> String {
    s.to_lowercase()
}

pub async fn search_tag_groups(ctx: &Ctx, a: &Args) -> R {
    let limit = a.i64("limit").unwrap_or(100);
    let res: anyhow::Result<Out> = async {
        let mut p = Params::new();
        if let Some(q) = a.str("q").filter(|q| !q.is_empty()) {
            p.set("q", q);
        }
        for n in a.strings("names").unwrap_or_default() {
            p.append("names[]", &n);
        }
        p.set("limit", limit.to_string());
        let (_, client) = ctx.site.ensure_selected()?;
        let body = client.get(&format!("/tag_groups/filter/search.json?{}", p.encode())).await?;
        let Some(rows) = get(&body, "results").and_then(Value::as_array) else {
            return Ok(json_error("Failed to search tag groups: malformed upstream response", Some(json!({ "code": "malformed_upstream_response" }))));
        };
        let mut results = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let tags = match get(r, "tags") {
                Some(Value::Array(t)) => Value::Array(t.iter().map(normalize_tag).collect::<anyhow::Result<Vec<_>>>()?),
                other => other.cloned().unwrap_or(Value::Null),
            };
            let mut issues = Vec::new();
            let pfx = |k: &str| vec!["results".to_string(), i.to_string(), k.to_string()];
            match get(r, "name").and_then(Value::as_str) {
                None => issues.push(invalid_type("string", get(r, "name"), pfx("name"))),
                Some("") => issues.push(too_small("string", 1, true, pfx("name"))),
                _ => {}
            }
            if !tags.is_array() {
                issues.push(invalid_type("array", Some(&tags), pfx("tags")));
            }
            if !issues.is_empty() {
                return Err(ZodErr(issues).into());
            }
            results.push(json!({ "name": r["name"], "tags": tags }));
        }
        let n = results.len() as i64;
        Ok(structured_response(json!({ "results": results, "meta": { "limit": limit, "returned": n, "truncated": n == limit } })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| tag_group_error("Failed to search tag groups", &e)))
}

pub async fn list_tag_groups(ctx: &Ctx, _a: &Args) -> R {
    if let Some(e) = require_admin(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(structured_response(
            json!({ "tag_groups": list_tag_groups_raw(&client).await? }),
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        if e.downcast_ref::<ZodErr>().is_some() {
            json_error(
                "Failed to list tag groups: malformed upstream response",
                Some(json!({ "code": "malformed_upstream_response" })),
            )
        } else {
            tag_group_error("Failed to list tag groups", &e)
        }
    }))
}

pub async fn get_tag_group_tool(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_admin(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(structured_response(
            json!({ "tag_group": get_tag_group(&client, a.i64("id").unwrap_or(0)).await? }),
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| tag_group_error("Failed to get tag group", &e)))
}

#[derive(Clone)]
struct Resolved {
    payload: Value,
    identity: String,
}

fn tag_rows(body: &Value) -> Vec<(i64, String)> {
    let mut rows: Vec<Value> = match (get(body, "tags"), get(body, "results")) {
        (Some(Value::Array(t)), _) => t.clone(),
        (_, Some(Value::Array(r))) => r.clone(),
        _ => vec![],
    };
    if let Some(Value::Array(groups)) = get(body, "extras").and_then(|e| e.get("tag_groups")) {
        for g in groups {
            if let Some(Value::Array(t)) = get(g, "tags") {
                rows.extend(t.iter().cloned());
            }
        }
    }
    rows.iter()
        .filter_map(|r| {
            let id = get(r, "id")
                .filter(|v| is_integer(Some(v)))
                .and_then(Value::as_f64)
                .filter(|i| *i > 0.0)? as i64;
            let name = coal(&[get(r, "name"), get(r, "text")])?;
            let name = name.as_str().filter(|n| !n.is_empty())?.to_string();
            Some((id, name))
        })
        .collect()
}

async fn resolve_selectors(
    client: &HttpClient,
    selectors: &[Value],
    allow_create: bool,
    known: Vec<(i64, String)>,
) -> anyhow::Result<Vec<Resolved>> {
    let mut inventory = tag_rows(&client.get("/tags.json").await?);
    inventory.extend(known);
    let mut by_id: HashMap<i64, (i64, String)> = HashMap::new();
    let mut by_name: HashMap<String, (i64, String)> = HashMap::new();
    for t in &inventory {
        by_id.insert(t.0, t.clone());
    }
    for t in &inventory {
        by_name.insert(folded(&t.1), t.clone());
    }
    let mut out = Vec::new();
    let mut identities = HashSet::new();
    let mut lookups = 0;
    for sel in selectors {
        let (resolved, creates) = if let Some(idv) = get(sel, "id") {
            let id = idv.as_i64().unwrap_or(0);
            let tag = match by_id.get(&id) {
                Some(t) => t.clone(),
                None => {
                    lookups += 1;
                    if lookups > 40 {
                        anyhow::bail!(
                            "Too many tag IDs require individual authoritative validation"
                        );
                    }
                    let body = match client.get(&format!("/tag/{id}/info.json")).await {
                        Ok(b) => b,
                        Err(e) if http_error(&e).is_some_and(|h| h.status == 404) => {
                            anyhow::bail!("Unknown or invisible tag ID {id}")
                        }
                        Err(e) => return Err(e),
                    };
                    let d = get(&body, "tag_info").cloned().unwrap_or(Value::Null);
                    let name = get(&d, "name")
                        .and_then(Value::as_str)
                        .filter(|n| !n.is_empty());
                    if get(&d, "id").and_then(Value::as_f64) != Some(id as f64) || name.is_none() {
                        anyhow::bail!("Unknown or invisible tag ID {id}");
                    }
                    let t = (id, name.unwrap().to_string());
                    by_id.insert(id, t.clone());
                    by_name.insert(folded(&t.1), t.clone());
                    t
                }
            };
            (
                Resolved {
                    payload: json!({ "id": tag.0 }),
                    identity: format!("id:{}", tag.0),
                },
                false,
            )
        } else {
            let name = get(sel, "name").and_then(Value::as_str).unwrap_or_default();
            match by_name.get(&folded(name)) {
                Some(t) => (
                    Resolved {
                        payload: json!({ "id": t.0 }),
                        identity: format!("id:{}", t.0),
                    },
                    false,
                ),
                None => (
                    Resolved {
                        payload: json!({ "name": name }),
                        identity: format!("name:{}", folded(name)),
                    },
                    true,
                ),
            }
        };
        if creates && !allow_create {
            let name = get(sel, "name").and_then(Value::as_str).unwrap_or_default();
            anyhow::bail!(
                "allow_tag_creation must be true before creating persistent tag '{name}'"
            );
        }
        if !identities.insert(resolved.identity.clone()) {
            anyhow::bail!("Tag selectors must resolve to unique tags");
        }
        out.push(resolved);
    }
    Ok(out)
}

async fn validate_permission_groups(
    client: &std::sync::Arc<HttpClient>,
    perms: &[(i64, String)],
) -> anyhow::Result<()> {
    let ids: Vec<i64> = perms.iter().map(|p| p.0).filter(|i| *i != 0).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let dir = fetch_all_groups(client, &TraversalOptions::default()).await?;
    if dir.meta.get("complete") != Some(&json!(true)) {
        let reason = dir
            .meta
            .get("truncated_reason")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        anyhow::bail!(
            "Cannot safely validate permission group IDs: directory is incomplete ({reason})"
        );
    }
    let known: HashSet<i64> = dir
        .groups
        .iter()
        .filter_map(|g| get(g, "id").and_then(Value::as_i64))
        .collect();
    let unknown: Vec<String> = ids
        .iter()
        .filter(|i| !known.contains(i))
        .map(|i| i.to_string())
        .collect();
    if !unknown.is_empty() {
        anyhow::bail!(
            "Unknown or invisible permission group IDs: {}",
            unknown.join(", ")
        );
    }
    Ok(())
}

fn complete_body(
    name: &Value,
    tags: &[Resolved],
    parent: Option<&Resolved>,
    one_per_topic: &Value,
    perms: &[(i64, String)],
) -> Value {
    let mut wire = Map::new();
    for (g, acc) in perms {
        wire.insert(g.to_string(), json!(if acc == "full" { 1 } else { 3 }));
    }
    let mut w = Value::Object(wire);
    js_key_order(&mut w);
    json!({
        "name": name,
        "tags": tags.iter().map(|t| t.payload.clone()).collect::<Vec<_>>(),
        "parent_tag": parent.map(|p| vec![p.payload.clone()]).unwrap_or_default(),
        "one_per_topic": one_per_topic,
        "permissions": w,
    })
}

fn same_permissions(l: &[(i64, String)], r: &[(i64, String)]) -> bool {
    let mut a = l.to_vec();
    let mut b = r.to_vec();
    a.sort_by_key(|p| p.0);
    b.sort_by_key(|p| p.0);
    a == b
}

fn group_tags(g: &Value) -> Vec<(i64, String)> {
    let mut v: Vec<(i64, String)> = arr(get(g, "tags"))
        .iter()
        .map(|t| {
            (
                t["id"].as_i64().unwrap_or(0),
                t["name"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    if let Some(p) = get(g, "parent_tag").filter(|p| !p.is_null()) {
        v.push((
            p["id"].as_i64().unwrap_or(0),
            p["name"].as_str().unwrap_or_default().to_string(),
        ));
    }
    v
}

fn err_text(e: &anyhow::Error) -> String {
    msg(e)
}

pub async fn create_tag_group(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = tag_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let name = a.str("name").unwrap_or_default().to_string();
        let existing = list_tag_groups_raw(&client).await?;
        if existing
            .iter()
            .any(|g| folded(g["name"].as_str().unwrap_or_default()) == folded(&name))
        {
            return Ok(json_error(
                "A tag group with this name already exists (case-insensitive advisory preflight)",
                Some(json!({ "code": "duplicate_name" })),
            ));
        }
        let tags = a.array("tags").cloned().unwrap_or_default();
        let parent_sel = a.get("parent_tag").cloned();
        let mut sels = tags.clone();
        if let Some(p) = &parent_sel {
            sels.push(p.clone());
        }
        let known: Vec<(i64, String)> = existing.iter().flat_map(group_tags).collect();
        let combined =
            resolve_selectors(&client, &sels, a.flag("allow_tag_creation"), known).await?;
        let members = &combined[..tags.len()];
        let parent = if parent_sel.is_some() {
            combined.last()
        } else {
            None
        };
        if parent.is_some_and(|p| members.iter().any(|m| m.identity == p.identity)) {
            return Ok(json_error(
                "parent_tag must not also be a member tag",
                Some(json!({ "code": "parent_member_conflict" })),
            ));
        }
        let perms = perms_of(a.get("permissions").unwrap_or(&Value::Null));
        validate_permission_groups(&client, &perms).await?;
        let body = complete_body(
            &json!(name),
            members,
            parent,
            &json!(a.flag("one_per_topic")),
            &perms,
        );
        let response = match mutation(
            &base,
            client.post_no_retry("/tag_groups.json", json!({ "tag_group": body })),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                if http_error(&e).is_none_or(|h| h.status >= 500) {
                    return Ok(outcome_unknown("Create tag group", 0, &err_text(&e)));
                }
                return Err(e);
            }
        };
        match normalize_tag_group(get(&response, "tag_group")) {
            Ok(g) => Ok(structured_response(json!({ "tag_group": g }))),
            Err(e) => Ok(outcome_unknown("Create tag group", 0, &err_text(&e))),
        }
    }
    .await;
    Ok(res.unwrap_or_else(|e| tag_group_error("Failed to create tag group", &e)))
}

const SYNTHETIC_WARNING: &str = "Current everyone/full permissions may be serializer-synthesized from a legacy empty permission-row set; this complete-state update materializes that policy upstream.";

pub async fn update_tag_group(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        let parent_requested = a.raw("parent_tag").is_some();
        let mutable = ["name", "tags", "one_per_topic", "permissions"].iter().any(|k| a.raw(k).is_some()) || parent_requested;
        if !mutable {
            return Ok(json_error("Provide at least one mutable field to update", Some(json!({ "code": "no_op" }))));
        }
        if let Some(e) = tag_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let current = get_tag_group(&client, id).await?;
        if current["state_hash"].as_str() != a.str("expected_state_hash") {
            return Ok(conflict(id, &current));
        }
        let cur_name = current["name"].as_str().unwrap_or_default().to_string();
        let desired_name = a.str("name").map(str::to_string).unwrap_or(cur_name.clone());
        if let Some(n) = a.str("name") {
            if folded(n) != folded(&cur_name) {
                let inv = list_tag_groups_raw(&client).await?;
                if inv.iter().any(|g| g["id"] != current["id"] && folded(g["name"].as_str().unwrap_or_default()) == folded(n)) {
                    return Ok(json_error(
                        "A different tag group already uses this name (case-insensitive advisory preflight)",
                        Some(json!({ "code": "duplicate_name" })),
                    ));
                }
            }
        }
        let cur_tag_ids: Vec<i64> = arr(current.get("tags")).iter().map(|t| t["id"].as_i64().unwrap_or(0)).collect();
        let cur_parent_id = current["parent_tag"].get("id").and_then(Value::as_i64);
        let member_sels: Vec<Value> =
            a.array("tags").cloned().unwrap_or_else(|| cur_tag_ids.iter().map(|i| json!({ "id": i })).collect());
        let parent_sel: Option<Value> = if parent_requested {
            a.get("parent_tag").cloned()
        } else {
            cur_parent_id.map(|i| json!({ "id": i }))
        };
        let mut sels = member_sels.clone();
        if let Some(p) = &parent_sel {
            sels.push(p.clone());
        }
        let combined = resolve_selectors(&client, &sels, a.flag("allow_tag_creation"), group_tags(&current)).await?;
        let members = &combined[..member_sels.len()];
        let parent = if parent_sel.is_some() { combined.last() } else { None };
        if parent.is_some_and(|p| members.iter().any(|m| m.identity == p.identity)) {
            return Ok(json_error("parent_tag must not also be a member tag", Some(json!({ "code": "parent_member_conflict" }))));
        }
        let removes_tags = cur_tag_ids.iter().any(|i| !members.iter().any(|m| m.identity == format!("id:{i}")));
        if removes_tags && !a.flag("confirm_tag_removal") {
            return Ok(json_error(
                "Replacing tags removes existing memberships; set confirm_tag_removal=true after review",
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        let removes_parent = cur_parent_id.is_some_and(|pid| parent.map(|p| p.identity.clone()) != Some(format!("id:{pid}")));
        if removes_parent && !a.flag("confirm_parent_removal") {
            return Ok(json_error(
                "Changing or clearing parent_tag removes the current parent relationship; set confirm_parent_removal=true",
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        let cur_perms = perms_of(&current["permissions"]);
        let new_perms = a.get("permissions").map(perms_of);
        let perms = new_perms.clone().unwrap_or(cur_perms.clone());
        if new_perms.as_ref().is_some_and(|p| !same_permissions(p, &cur_perms)) && !a.flag("confirm_permission_replacement") {
            return Ok(json_error(
                "Permission updates replace the complete permission set; set confirm_permission_replacement=true",
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        validate_permission_groups(&client, &perms).await?;
        let desired_ids: Vec<i64> = members.iter().filter_map(|m| m.payload.get("id").and_then(Value::as_i64)).collect();
        let same_members =
            desired_ids.len() == members.len() && desired_ids.len() == cur_tag_ids.len() && desired_ids.iter().all(|i| cur_tag_ids.contains(i));
        let same_parent = match parent {
            None => current["parent_tag"].is_null(),
            Some(p) => p.payload.get("id").and_then(Value::as_i64).is_some_and(|i| Some(i) == cur_parent_id),
        };
        let one = a.get("one_per_topic").cloned().unwrap_or(current["one_per_topic"].clone());
        if desired_name == cur_name && same_members && same_parent && one == current["one_per_topic"] && same_permissions(&perms, &cur_perms) {
            return Ok(json_error("Requested mutable values are already the current tag-group state", Some(json!({ "code": "no_op" }))));
        }
        let warning = cur_perms.len() == 1 && cur_perms[0].0 == 0 && cur_perms[0].1 == "full";
        if warning && !a.flag("acknowledge_possible_synthetic_permission_materialization") {
            return Ok(json_error(
                format!("{SYNTHETIC_WARNING} Set acknowledge_possible_synthetic_permission_materialization=true after review."),
                Some(json!({ "code": "confirmation_required" })),
            ));
        }
        let body = complete_body(&json!(desired_name), members, parent, &one, &perms);
        let response = match mutation(&base, client.put_no_retry(&format!("/tag_groups/{id}.json"), json!({ "tag_group": body }))).await {
            Ok(r) => r,
            Err(e) => {
                if http_error(&e).is_none_or(|h| h.status >= 500) {
                    return Ok(outcome_unknown("Update tag group", id, &err_text(&e)));
                }
                return Err(e);
            }
        };
        if get(&response, "success") != Some(&json!("OK")) || !get(&response, "tag_group").is_some_and(truthy) {
            return Ok(outcome_unknown("Update tag group", id, "Upstream did not return the expected success and tag_group acknowledgement"));
        }
        if let Err(e) = normalize_tag_group(get(&response, "tag_group")) {
            return Ok(outcome_unknown("Update tag group", id, &err_text(&e)));
        }
        let post = match get_tag_group(&client, id).await {
            Ok(p) => p,
            Err(e) => return Ok(outcome_unknown("Update tag group", id, &err_text(&e))),
        };
        let mut out = Map::new();
        out.insert("tag_group".into(), post);
        if warning {
            out.insert("warnings".into(), json!([SYNTHETIC_WARNING]));
        }
        Ok(structured_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| tag_group_error("Failed to update tag group", &e)))
}

pub async fn delete_tag_group(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = tag_write(ctx) {
            return Ok(e);
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let current = get_tag_group(&client, id).await?;
        if current["id"].as_i64() != Some(id) {
            return Ok(json_error(
                "Fresh tag-group detail ID does not match the requested ID",
                Some(json!({ "code": "identity_mismatch", "requested_id": id, "returned_id": current["id"] })),
            ));
        }
        if current["name"].as_str() != a.str("name") {
            return Ok(json_error(
                "Exact current tag-group name does not match",
                Some(json!({ "code": "identity_mismatch", "id": current["id"], "current_name": current["name"] })),
            ));
        }
        if current["state_hash"].as_str() != a.str("expected_state_hash") {
            return Ok(conflict(id, &current));
        }
        let response = match mutation(&base, client.delete_no_retry(&format!("/tag_groups/{id}.json"), None)).await {
            Ok(r) => r,
            Err(e) => {
                if http_error(&e).is_none_or(|h| h.status >= 500) {
                    return Ok(outcome_unknown("Delete tag group", id, &err_text(&e)));
                }
                return Err(e);
            }
        };
        if get(&response, "success") != Some(&json!("OK")) {
            return Ok(outcome_unknown("Delete tag group", id, "Upstream did not return the expected success acknowledgement"));
        }
        match get_tag_group(&client, id).await {
            Ok(_) => return Ok(outcome_unknown("Delete tag group", id, "Post-delete read still returned the tag group")),
            Err(e) => {
                if http_error(&e).is_none_or(|h| h.status != 404) {
                    return Ok(outcome_unknown("Delete tag group", id, &err_text(&e)));
                }
            }
        }
        Ok(structured_response(json!({
            "deleted": true, "id": current["id"], "name": current["name"],
            "impact": {
                "member_tags": current["tags"], "parent_tag": current["parent_tag"], "permissions": current["permissions"],
                "category_relationships": {
                    "included": false,
                    "reason": "The bounded category projection does not authoritatively expose allowed/required tag-group relationships; no category N+1 fan-out was performed.",
                },
                "dependency_discovery_exhaustive": false,
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| tag_group_error("Failed to delete tag group", &e)))
}
