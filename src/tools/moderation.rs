//! Review-queue / moderation tools (tools/builtin/moderation/*).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::projections::project_list_topic;
use crate::ctx::Ctx;
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

const CONTENT_LIMIT: usize = 4000;

fn bounded(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) => {
            if utf16_len(s) > CONTENT_LIMIT {
                json!(format!("{}…", utf16_slice(s, CONTENT_LIMIT)))
            } else {
                json!(s)
            }
        }
        other => coal_or(&[other], Value::Null),
    }
}

fn bounded_record(v: Option<&Value>) -> Value {
    let Some(Value::Object(o)) = v else {
        return Value::Null;
    };
    let mut m = Map::new();
    for (k, item) in o {
        let val = match item {
            Value::Array(a) => Value::Array(a.iter().take(100).map(|x| bounded(Some(x))).collect()),
            other => bounded(Some(other)),
        };
        m.insert(k.clone(), val);
    }
    Value::Object(m)
}

/// `value(source, ...keys)`: first key that is not undefined.
fn value(src: Option<&Value>, keys: &[&str]) -> Value {
    for k in keys {
        if let Some(v) = src.and_then(|s| s.as_object()).and_then(|o| o.get(*k)) {
            return v.clone();
        }
    }
    Value::Null
}

fn normalize_action(a: &Value) -> Value {
    let s = Some(a);
    json!({
        "id": value(s, &["id", "action_id"]),
        "label": value(s, &["label", "name", "title"]),
        "icon": value(s, &["icon"]),
        "button_class": value(s, &["button_class"]),
        "confirm_message": value(s, &["confirm_message", "confirm"]),
        "confirm_destructive": value(s, &["confirm_destructive"]),
        "description": value(s, &["description"]),
        "completed_message": value(s, &["completed_message"]),
        "server_action": value(s, &["server_action"]),
        "client_action": value(s, &["client_action"]),
        "require_reject_reason": value(s, &["require_reject_reason"]),
        "additional_fields": coal_or(&[get(a, "additional_fields"), get(a, "fields")], json!([])),
    })
}

fn sv(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(x) => js_string(x),
    }
}

fn available_actions(reviewable: &Value, root: &Value) -> Vec<Value> {
    let root_actions = arr(get(root, "actions"));
    let resolve_action = |c: &Value| -> Value {
        if c.is_object() || c.is_array() {
            return c.clone();
        }
        root_actions
            .iter()
            .find(|a| sv(get(a, "id")) == sv(Some(c)))
            .cloned()
            .unwrap_or_else(|| json!({ "id": c }))
    };
    let root_bundles = arr(get(root, "bundled_actions"));
    let resolve_bundle = |c: &Value| -> Option<Value> {
        if c.is_object() || c.is_array() {
            return Some(c.clone());
        }
        root_bundles
            .iter()
            .find(|b| sv(get(b, "id")) == sv(Some(c)))
            .cloned()
    };
    let mut cands: Vec<Value> = Vec::new();
    let direct = coal(&[
        get(reviewable, "available_actions"),
        get(reviewable, "actions"),
        get(reviewable, "action_ids"),
    ]);
    if let Some(Value::Array(d)) = &direct {
        cands.extend(d.iter().map(resolve_action));
    }
    if let Some(Value::Array(refs)) = coal(&[
        get(reviewable, "bundled_actions"),
        get(reviewable, "bundled_action_ids"),
    ]) {
        for r in &refs {
            if let Some(b) = resolve_bundle(r) {
                if let Some(Value::Array(acts)) = coal(&[get(&b, "actions"), get(&b, "action_ids")])
                {
                    cands.extend(acts.iter().map(resolve_action));
                }
            }
        }
    }
    if cands.is_empty() {
        if let Some(Value::Array(ra)) = get(root, "reviewable_actions") {
            cands.extend(
                ra.iter()
                    .filter(|a| {
                        get(a, "reviewable_id").is_none()
                            || sv(get(a, "reviewable_id")) == sv(get(reviewable, "id"))
                    })
                    .cloned(),
            );
        }
    }
    let mut keys: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();
    for c in cands {
        let k = sv(coal(&[get(&c, "id"), get(&c, "action_id")]).as_ref());
        if let Some(i) = keys.iter().position(|x| *x == k) {
            vals[i] = c;
        } else {
            keys.push(k);
            vals.push(c);
        }
    }
    vals.iter().map(normalize_action).collect()
}

fn allowed_field_names(action: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !names.contains(&n) {
            names.push(n);
        }
    };
    match coal(&[get(action, "additional_fields"), get(action, "fields")]) {
        Some(Value::Array(fs)) => {
            for f in fs {
                match &f {
                    Value::String(s) => add(s.clone()),
                    Value::Object(_) => {
                        if let Some(Value::String(n)) =
                            coal(&[get(&f, "name"), get(&f, "id"), get(&f, "key")])
                        {
                            add(n);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Value::Object(o)) => {
            for k in o.keys() {
                add(k.clone());
            }
        }
        _ => {}
    }
    names
}

fn related(reviewable: &Value, root: &Value, own: &str, root_key: &str) -> Vec<Value> {
    if let Some(Value::Array(a)) = get(reviewable, own) {
        return a.clone();
    }
    if let Some(Value::Array(a)) = get(root, root_key) {
        return a
            .iter()
            .filter(|i| sv(get(i, "reviewable_id")) == sv(get(reviewable, "id")))
            .cloned()
            .collect();
    }
    vec![]
}

fn c(vs: &[Option<&Value>]) -> Value {
    coal(vs).unwrap_or(Value::Null)
}

fn normalize_reviewable(r: &Value, root: &Value) -> Value {
    let s = Some(r);
    let raw_status = value(s, &["status", "status_name"]);
    let raw_priority = value(s, &["priority", "priority_name"]);
    let score_refs = coal(&[
        get(r, "reviewable_scores"),
        get(r, "reviewable_score_ids"),
        get(r, "scores"),
    ]);
    let root_scores = arr(get(root, "reviewable_scores"));
    let scores: Vec<Value> = match &score_refs {
        Some(Value::Array(refs)) => refs
            .iter()
            .filter_map(|sc| {
                if sc.is_object() || sc.is_array() {
                    Some(sc.clone())
                } else {
                    root_scores
                        .iter()
                        .find(|x| sv(get(x, "id")) == sv(Some(sc)))
                        .cloned()
                }
            })
            .filter(truthy)
            .collect(),
        _ => root_scores
            .iter()
            .filter(|x| sv(get(x, "reviewable_id")) == sv(get(r, "id")))
            .cloned()
            .collect(),
    };
    let histories: Vec<Value> = related(r, root, "history", "reviewable_histories")
        .iter()
        .take(100)
        .map(|i| {
            json!({
                "id": c(&[get(i, "id")]), "created_at": c(&[get(i, "created_at")]), "status": c(&[get(i, "status")]),
                "created_by_id": c(&[get(i, "created_by_id"), get(i, "user_id")]), "details": bounded_record(get(i, "details")),
            })
        })
        .collect();
    let notes: Vec<Value> = related(r, root, "notes", "reviewable_notes")
        .iter()
        .take(100)
        .map(|i| {
            json!({
                "id": c(&[get(i, "id")]), "created_at": c(&[get(i, "created_at")]), "user_id": c(&[get(i, "user_id")]),
                "text": bounded(coal(&[get(i, "text"), get(i, "note"), get(i, "raw")]).as_ref()),
            })
        })
        .collect();
    let status_name = |v: &Value| match v.as_f64() {
        Some(0.0) => json!("pending"),
        Some(1.0) => json!("approved"),
        Some(2.0) => json!("rejected"),
        Some(3.0) => json!("ignored"),
        Some(4.0) => json!("deleted"),
        _ => json!("unknown"),
    };
    let prio_name = |v: &Value| match v.as_f64() {
        Some(0.0) => json!("low"),
        Some(5.0) => json!("medium"),
        Some(10.0) => json!("high"),
        _ => json!("unknown"),
    };
    let topic = get(r, "topic")
        .filter(|t| t.is_object() || t.is_array())
        .map(project_list_topic)
        .unwrap_or(Value::Null);
    let payload_raw = get(r, "payload").and_then(|p| get(p, "raw"));
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    put("id", value(s, &["id"]));
    put("type", value(s, &["type", "reviewable_type"]));
    put(
        "status",
        if raw_status.is_number() {
            status_name(&raw_status)
        } else {
            raw_status.clone()
        },
    );
    put(
        "status_id",
        if raw_status.is_number() {
            raw_status.clone()
        } else {
            Value::Null
        },
    );
    put(
        "priority",
        if raw_priority.is_number() {
            prio_name(&raw_priority)
        } else {
            raw_priority.clone()
        },
    );
    put(
        "priority_id",
        if raw_priority.is_number() {
            raw_priority.clone()
        } else {
            Value::Null
        },
    );
    put("score", value(s, &["score"]));
    put("created_at", value(s, &["created_at"]));
    put("updated_at", value(s, &["updated_at"]));
    put("topic_id", value(s, &["topic_id", "target_topic_id"]));
    put("topic", topic);
    put("category_id", value(s, &["category_id"]));
    put("post_id", value(s, &["post_id", "target_post_id"]));
    put("target_user_id", value(s, &["target_user_id", "user_id"]));
    put("created_by_id", value(s, &["created_by_id"]));
    put("target_created_by_id", value(s, &["target_created_by_id"]));
    put("target_id", value(s, &["target_id"]));
    put("target_type", value(s, &["target_type"]));
    put("target_url", value(s, &["target_url"]));
    put("target_created_at", value(s, &["target_created_at"]));
    put("raw", bounded(Some(&c(&[get(r, "raw"), payload_raw]))));
    put(
        "excerpt",
        bounded(Some(&c(&[get(r, "excerpt"), get(r, "cooked")]))),
    );
    put("payload", bounded_record(get(r, "payload")));
    put("claimed_by_id", value(s, &["claimed_by_id"]));
    put("claimed_by", c(&[get(r, "claimed_by")]));
    put("version", value(s, &["version"]));
    put(
        "editable_fields",
        coal_or(&[get(r, "editable_fields")], json!([])),
    );
    put("histories", Value::Array(histories));
    put("notes", Value::Array(notes));
    put("plugin_fields", bounded_record(get(r, "plugin_fields")));
    put("scores", Value::Array(scores));
    put(
        "available_actions",
        Value::Array(available_actions(r, root)),
    );
    Value::Object(m)
}

fn side_loads(data: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    let users: Vec<Value> = arr(get(data, "users"))
        .iter()
        .map(|u| {
            let s = Some(u);
            json!({ "id": value(s, &["id"]), "username": value(s, &["username"]), "name": value(s, &["name"]), "avatar_template": value(s, &["avatar_template"]) })
        })
        .collect();
    let topics: Vec<Value> = arr(get(data, "topics"))
        .iter()
        .map(project_list_topic)
        .collect();
    let cats: Vec<Value> = arr(get(data, "categories"))
        .iter()
        .map(|cat| {
            let s = Some(cat);
            json!({ "id": value(s, &["id"]), "name": value(s, &["name"]), "slug": value(s, &["slug"]), "color": value(s, &["color"]) })
        })
        .collect();
    m.insert("users".into(), Value::Array(users));
    m.insert("topics".into(), Value::Array(topics));
    m.insert("categories".into(), Value::Array(cats));
    m
}

fn raw_reviewable(data: &Value) -> Value {
    coal(&[get(data, "reviewable")])
        .or_else(|| {
            if let Some(Value::Array(a)) = get(data, "reviewables") {
                Some(a.first().cloned().unwrap_or(Value::Null))
            } else {
                None
            }
        })
        .unwrap_or_else(|| data.clone())
}

fn review_context(data: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(
        "reviewable".into(),
        normalize_reviewable(&raw_reviewable(data), data),
    );
    m.extend(side_loads(data));
    m
}

fn error_details(body: &Value) -> Option<String> {
    if !body.is_object() && !body.is_array() {
        return None;
    }
    match coal(&[get(body, "errors"), get(body, "error")]) {
        Some(Value::Array(a)) => Some(
            a.iter()
                .map(|x| {
                    if x.is_null() {
                        "null".to_string()
                    } else {
                        js_string(x)
                    }
                })
                .collect::<Vec<_>>()
                .join("; "),
        ),
        Some(v @ (Value::String(_) | Value::Number(_))) => Some(js_string(&v)),
        _ => None,
    }
}

fn moderation_error(action: &str, e: &anyhow::Error, context: Map<String, Value>) -> Out {
    let attempted = context.get("mutation_attempted") == Some(&json!(true));
    if let Some(h) = http_error(e) {
        let label = match h.status {
            400 => Some("invalid review queue filters or parameters"),
            401 => Some("authentication required"),
            403 => Some("not permitted to access this reviewable"),
            404 if attempted => Some(
                "the action request returned not found after preflight; the outcome is unknown and must be verified before retrying",
            ),
            404 => Some("reviewable not found, not visible, or already removed"),
            409 => Some("reviewable version or claim conflict; refresh and retry"),
            422 => Some("invalid or unavailable reviewable action or fields"),
            429 => Some("rate limited; wait before retrying"),
            _ => None,
        };
        let message = error_details(&h.body).unwrap_or_else(|| {
            label
                .map(str::to_string)
                .unwrap_or_else(|| h.message.clone())
        });
        let mut d = Map::new();
        d.insert("status".into(), json!(h.status));
        d.extend(context);
        if h.status == 404 && attempted {
            d.insert("outcome".into(), json!("unknown"));
            d.insert("retryable".into(), json!(false));
        }
        if h.status == 429 {
            d.insert("retryable".into(), json!(true));
            if let Some(cap) = regex::Regex::new(r"(?i)wait(?:\s+for)?\s+(\d+)\s+seconds?")
                .unwrap()
                .captures(&message)
            {
                d.insert(
                    "retry_after_seconds".into(),
                    json!(cap[1].parse::<f64>().unwrap_or(0.0) as i64),
                );
            }
        }
        return json_error(
            format!("Failed to {action}: {message}"),
            Some(Value::Object(d)),
        );
    }
    json_error(
        format!("Failed to {action}: {}", msg(e)),
        Some(Value::Object(context)),
    )
}

pub async fn get_review_queue_count(ctx: &Ctx, _a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, "/review/count.json").await?;
        let count = if data.is_number() { data.clone() } else { c(&[get(&data, "count")]) };
        Ok(json_response(json!({
            "count": count, "unit": "pending_reviewable_queue_items", "status": "pending", "scope": "visible_to_authenticated_user",
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| moderation_error("get review queue count", &e, Map::new())))
}

fn optional_text(v: &Value) -> Option<&Value> {
    match v {
        Value::String(s) => {
            let n = s.trim().to_lowercase();
            if n.is_empty() || n == "all" || n == "any" {
                None
            } else {
                Some(v)
            }
        }
        Value::Null => None,
        other => Some(other),
    }
}

pub async fn list_reviewables(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let offset = a.i64("offset").unwrap_or(0);
        let mut p = Params::new();
        p.set("offset", offset.to_string());
        let props = crate::catalog::entry("discourse_list_reviewables")
            .and_then(|e| e.input_schema().get("properties"))
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for k in props {
            if k == "offset" {
                continue;
            }
            let Some(v) = a.raw(&k) else { continue };
            let v = if k == "status" || k == "topic_id" || k == "category_id" {
                Some(v).filter(|v| !v.is_null())
            } else {
                optional_text(v)
            };
            let Some(v) = v else { continue };
            if (k == "topic_id" || k == "category_id") && v.as_f64() == Some(0.0) {
                continue;
            }
            p.set(&k, js_string(v));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, &format!("/review.json?{}", p.encode())).await?;
        let reviewables: Vec<Value> = arr(get(&data, "reviewables"))
            .iter()
            .map(|i| normalize_reviewable(i, &data))
            .collect();
        let meta_src = get(&data, "meta");
        let mg = |k: &str| meta_src.and_then(|m| get(m, k));
        let total = coal(&[
            mg("total_rows_reviewables"),
            mg("total"),
            get(&data, "total"),
        ])
        .filter(Value::is_number);
        let explicit = coal(&[mg("has_more"), get(&data, "has_more")]);
        let cont = coal(&[
            mg("load_more_reviewables"),
            get(&data, "more_reviewables_url"),
        ]);
        let n = reviewables.len() as f64;
        let has_more = match explicit {
            Some(Value::Bool(b)) => b,
            _ => {
                cont.as_ref().is_some_and(truthy)
                    || total
                        .as_ref()
                        .and_then(Value::as_f64)
                        .is_some_and(|t| (offset as f64) + n < t)
            }
        };
        let mut meta = Map::new();
        meta.insert("offset".into(), json!(offset));
        meta.insert("per_page".into(), json!(10));
        meta.insert("returned".into(), json!(reviewables.len()));
        meta.insert("has_more".into(), json!(has_more));
        meta.insert(
            "next_offset".into(),
            if has_more {
                json!(offset + 10)
            } else {
                Value::Null
            },
        );
        meta.insert("scope".into(), json!("visible_to_authenticated_user"));
        meta.insert("status".into(), c(&[a.get("status")]));
        if let Some(t) = total {
            meta.insert("total".into(), t);
        }
        let mut out = Map::new();
        out.insert("reviewables".into(), Value::Array(reviewables));
        out.extend(side_loads(&data));
        out.insert("meta".into(), Value::Object(meta));
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| moderation_error("list reviewables", &e, Map::new())))
}

pub async fn list_reviewable_topics(ctx: &Ctx, _a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, "/review/topics.json").await?;
        let source: Vec<Value> = match (get(&data, "reviewable_topics"), get(&data, "topics"), &data) {
            (Some(Value::Array(a)), _, _) | (_, Some(Value::Array(a)), _) | (_, _, Value::Array(a)) => a.clone(),
            _ => vec![],
        };
        let topics: Vec<Value> = source
            .iter()
            .map(|rec| {
                let topic = c(&[get(rec, "topic")]);
                let topic = if topic.is_null() { rec.clone() } else { topic };
                let mut m = match project_list_topic(&topic) {
                    Value::Object(o) => o,
                    _ => Map::new(),
                };
                let stats = get(rec, "stats");
                let sg = |k: &str| stats.and_then(|s| get(s, k));
                m.insert("score_count".into(), c(&[get(rec, "score_count"), get(rec, "flag_count"), get(rec, "count"), sg("count")]));
                m.insert(
                    "unique_flagger_count".into(),
                    c(&[get(rec, "unique_flagger_count"), get(rec, "flagger_count"), get(rec, "unique_users"), sg("unique_users")]),
                );
                m.insert("reviewable_score".into(), c(&[get(rec, "reviewable_score")]));
                m.insert("claimed_by_id".into(), c(&[get(rec, "claimed_by_id"), get(&topic, "claimed_by_id")]));
                m.insert("claimed_by".into(), c(&[get(rec, "claimed_by"), get(&topic, "claimed_by")]));
                Value::Object(m)
            })
            .collect();
        Ok(json_response(json!({
            "topics": topics,
            "meta": {
                "exhaustive": false,
                "scope": "pending topics at or above Discourse's minimum review priority",
                "count_field": "score_count counts review score/flag records, not reviewable queue items",
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| moderation_error("list reviewable topics", &e, Map::new())))
}

pub async fn get_reviewable(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let id = a.i64("reviewable_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, &format!("/review/{id}.json")).await?;
        let mut out = review_context(&data);
        if a.flag("include_explanation") {
            out.insert(
                "explanation".into(),
                paced_get(&base, &client, &format!("/review/{id}/explain.json")).await?,
            );
        }
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| moderation_error("get reviewable", &e, Map::new())))
}

pub async fn get_user_moderation_summary(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let username = a.str("username").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let d = paced_get(
            &base,
            &client,
            &format!("/u/{}/staff-info.json", encode_component(&username)),
        )
        .await?;
        Ok(json_response(json!({
            "username": username,
            "deleted_posts": c(&[get(&d, "number_of_deleted_posts")]),
            "flags_received": c(&[get(&d, "number_of_flags")]),
            "flags_given": c(&[get(&d, "number_of_flags_given")]),
            "silencings": c(&[get(&d, "number_of_silencings")]),
            "suspensions": c(&[get(&d, "number_of_suspensions")]),
            "warnings_received": c(&[get(&d, "warnings_received_count")]),
            "rejected_posts": c(&[get(&d, "number_of_rejected_posts")]),
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        upstream_error(
            &format!("Failed to get moderation summary for {username}"),
            &e,
        )
    }))
}

fn helper_bounded(v: Option<&Value>, limit: usize) -> Value {
    match v {
        None | Some(Value::Null) => Value::Null,
        Some(x) => json!(utf16_slice(&js_string(x), limit)),
    }
}

fn bound_change(v: &Value, limit: usize) -> Value {
    match v {
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, item) in o {
                let b = if item.is_object() || item.is_array() {
                    helper_bounded(Some(&json!(json_text(item))), limit)
                } else {
                    helper_bounded(Some(item), limit)
                };
                m.insert(k.clone(), b);
            }
            Value::Object(m)
        }
        other => helper_bounded(Some(other), limit),
    }
}

pub async fn get_post_revision(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let post_id = a.i64("post_id").unwrap_or(0);
    let revision = a.get("revision").cloned().unwrap_or(json!("latest"));
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let d = paced_get(
            &base,
            &client,
            &format!("/posts/{post_id}/revisions/{}.json", js_string(&revision)),
        )
        .await?;
        let limit = ctx.max_read();
        let mut m = Map::new();
        m.insert("post_id".into(), json!(post_id));
        m.insert(
            "revision".into(),
            coal_or(
                &[get(&d, "current_revision"), get(&d, "version")],
                revision.clone(),
            ),
        );
        m.insert(
            "previous_revision".into(),
            c(&[get(&d, "previous_revision")]),
        );
        m.insert("next_revision".into(), c(&[get(&d, "next_revision")]));
        m.insert("created_at".into(), c(&[get(&d, "created_at")]));
        m.insert(
            "edit_reason".into(),
            helper_bounded(get(&d, "edit_reason"), limit),
        );
        m.insert(
            "actor".into(),
            json!({
                "username": c(&[get(&d, "display_username"), get(&d, "username")]),
                "name": c(&[get(&d, "acting_user_name")]),
                "avatar_template": c(&[get(&d, "avatar_template")]),
            }),
        );
        for k in [
            "previous_hidden",
            "current_hidden",
            "current_version",
            "version_count",
        ] {
            m.insert(k.into(), c(&[get(&d, k)]));
        }
        for k in [
            "body_changes",
            "title_changes",
            "user_changes",
            "reply_to_post_number_changes",
            "tags_changes",
            "category_id_changes",
            "wiki_changes",
            "post_type_changes",
            "locale_changes",
        ] {
            if let Some(v) = get(&d, k) {
                m.insert(k.into(), bound_change(v, limit));
            }
        }
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        upstream_error(&format!("Failed to get revision for post {post_id}"), &e)
    }))
}

pub async fn perform_reviewable_action(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
        return Ok(e);
    }
    let id = a.i64("reviewable_id").unwrap_or(0);
    let action_id = a.str("action_id").unwrap_or_default().to_string();
    let expected = a.get("expected_version").cloned();
    let fields = a
        .get("additional_fields")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let (base, client) = ctx.site.ensure_selected()?;
    let mut attempted = false;
    let mut performed: Option<String> = None;
    let fut = async {
        let fresh = client.get(&format!("/review/{id}.json")).await?;
        let reviewable = raw_reviewable(&fresh);
        let Some(action) = available_actions(&reviewable, &fresh)
            .into_iter()
            .find(|c| sv(c.get("id")) == action_id || sv(c.get("server_action")) == action_id)
        else {
            return Ok(json_error(
                "Reviewable action is not currently available; refresh detail and use one exact available action ID",
                Some(json!({ "reviewable_id": id, "action_id": action_id })),
            ));
        };
        let p = match action.get("server_action") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => sv(action.get("id")),
        };
        performed = Some(p.clone());
        let Some(current) = get(&reviewable, "version")
            .filter(|v| v.is_number())
            .cloned()
        else {
            return Ok(json_error(
                "Fresh reviewable response did not include a usable version; action was not performed",
                Some(json!({ "reviewable_id": id })),
            ));
        };
        if let Some(ev) = &expected {
            if ev.as_f64() != current.as_f64() {
                return Ok(json_error(
                    "Reviewable version changed; action was not performed",
                    Some(
                        json!({ "reviewable_id": id, "expected_version": ev, "current_version": current }),
                    ),
                ));
            }
        }
        let mut allowed = allowed_field_names(&action);
        if action.get("require_reject_reason") == Some(&json!(true))
            && !allowed.contains(&"reject_reason".to_string())
        {
            allowed.push("reject_reason".into());
        }
        let disallowed: Vec<&String> = fields.keys().filter(|k| !allowed.contains(k)).collect();
        if !disallowed.is_empty() {
            return Ok(json_error(
                "Additional fields are not allowed by the selected action contract",
                Some(
                    json!({ "reviewable_id": id, "action_id": action_id, "disallowed_fields": disallowed, "allowed_fields": allowed }),
                ),
            ));
        }
        attempted = true;
        let mut body = Map::new();
        body.insert("version".into(), current.clone());
        for (k, v) in &fields {
            body.insert(k.clone(), v.clone());
        }
        let result = client
            .put(
                &format!("/review/{id}/perform/{}.json", encode_component(&p)),
                Value::Object(body),
            )
            .await?;
        let pr = coal_or(&[get(&result, "reviewable_perform_result")], result.clone());
        let reviewable_out = if get(&result, "reviewable").is_some_and(truthy) {
            review_context(&result)
                .remove("reviewable")
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        Ok(json_response(json!({
            "success": coal_or(&[get(&pr, "success")], json!(true)),
            "reviewable_id": id,
            "requested_action_id": action_id,
            "performed_action": p,
            "removed_reviewable_ids": coal_or(&[get(&pr, "remove_reviewable_ids")], json!([])),
            "version": c(&[get(&pr, "version")]),
            "remaining_reviewable_count": c(&[get(&pr, "reviewable_count")]),
            "unseen_reviewable_count": c(&[get(&pr, "unseen_reviewable_count")]),
            "reviewable": reviewable_out,
            "upstream_result": pr,
        })))
    };
    let r: anyhow::Result<Out> = with_rate_limit(&format!("discourse-api:{base}"), 1000, fut).await;
    Ok(r.unwrap_or_else(|e| {
        let mut cx = Map::new();
        cx.insert("reviewable_id".into(), json!(id));
        cx.insert("action_id".into(), json!(action_id));
        if let Some(p) = &performed {
            cx.insert("performed_action".into(), json!(p));
        }
        cx.insert("mutation_attempted".into(), json!(attempted));
        moderation_error("perform reviewable action", &e, cx)
    }))
}
