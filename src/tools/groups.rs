//! Group tools (tools/builtin/groups/*).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::projections::project_post;
use crate::ctx::Ctx;
use crate::directories::{TraversalOptions, fetch_all_groups};
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

const GROUP_DIRECTORY_PAGE_SIZE: i64 = 36;

/// groups/common.ts groupError().
fn group_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(h) = http_error(e) {
        let details = coal(&[
            get(&h.body, "errors"),
            get(&h.body, "error"),
            get(&h.body, "failed"),
        ]);
        if let Some(d) = details.filter(truthy) {
            let text = match &d {
                Value::Array(a) => a
                    .iter()
                    .map(|x| {
                        if x.is_null() {
                            String::new()
                        } else {
                            js_string(x)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
                other => js_string(other),
            };
            return json_error(
                format!("Failed to {action}: {text}"),
                Some(json!({ "status": h.status })),
            );
        }
        if h.status == 404 {
            return json_error(
                format!(
                    "Failed to {action}: group or user not found, not visible, or access denied"
                ),
                Some(json!({ "status": 404 })),
            );
        }
        if h.status == 429 {
            return json_error(
                format!("Failed to {action}: rate limited; retry later"),
                Some(json!({ "status": 429 })),
            );
        }
    }
    json_error(format!("Failed to {action}: {}", msg(e)), None)
}

/// groups/common.ts queryString(): skips undefined only.
fn group_query(a: &Args, keys: &[&str], extra: &[(&str, &str)]) -> String {
    let mut p = Params::new();
    for k in keys {
        if let Some(v) = a.get(k) {
            p.set(k, js_string(v));
        }
    }
    for (k, v) in extra {
        p.set(k, *v);
    }
    let q = p.encode();
    if q.is_empty() { q } else { format!("?{q}") }
}

/// zod `.passthrough()` output: shape keys first, then the rest in input order.
fn passthrough_group(g: &Value) -> Value {
    let Some(o) = g.as_object() else {
        return g.clone();
    };
    let mut m = Map::new();
    for k in ["id", "name"] {
        if let Some(v) = o.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    for (k, v) in o {
        if k != "id" && k != "name" {
            m.insert(k.clone(), v.clone());
        }
    }
    Value::Object(m)
}

fn valid_group_record(g: &Value) -> bool {
    let id_ok = get(g, "id")
        .and_then(Value::as_f64)
        .is_some_and(|i| i > 0.0 && i.fract() == 0.0 && i <= 9007199254740991.0);
    let name_ok = get(g, "name")
        .and_then(Value::as_str)
        .is_some_and(|n| !n.is_empty());
    id_ok && name_ok
}

fn load_more_invalid(v: &Option<Value>) -> Option<Out> {
    match v {
        Some(x) if !x.is_null() && !x.is_string() => Some(json_error(
            "Validation failed",
            Some(
                json!({ "issues": [{ "path": "load_more_groups", "message": format!("Invalid input: expected string, received {}", js_type(x)) }] }),
            ),
        )),
        _ => None,
    }
}

fn js_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub async fn list_groups(ctx: &Ctx, a: &Args) -> R {
    let single_page = !a.0.is_empty();
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        if !single_page {
            let dir = fetch_all_groups(&client, &TraversalOptions::default()).await?;
            if dir.meta.get("truncated_reason") == Some(&json!("upstream_error"))
                && dir.meta.get("error").and_then(Value::as_str).is_some_and(|e| e.starts_with("Malformed"))
            {
                return Ok(json_error(
                    "Failed to list groups: malformed upstream group record",
                    Some(json!({ "code": "malformed_upstream_response" })),
                ));
            }
            if let Some(e) = load_more_invalid(&dir.load_more_groups) {
                return Ok(e);
            }
            let mut m = Map::new();
            m.insert("groups".into(), Value::Array(dir.groups.iter().map(passthrough_group).collect()));
            m.insert("meta".into(), dir.meta.clone());
            if let Some(e) = dir.extras.clone().filter(|_| true) {
                m.insert("extras".into(), e);
            }
            insert_some(&mut m, "total_rows_groups", dir.total_rows_groups.map(|t| json!(t)));
            insert_some(&mut m, "load_more_groups", dir.load_more_groups.clone());
            return Ok(structured_response(Value::Object(m)));
        }
        let q = group_query(a, &["page", "order", "asc", "filter", "username", "type"], &[]);
        let raw = client.get(&format!("/groups.json{q}")).await?;
        let Some(list) = get(&raw, "groups").and_then(Value::as_array).filter(|l| l.iter().all(valid_group_record)) else {
            return Ok(json_error(
                "Failed to list groups: malformed upstream group record",
                Some(json!({ "code": "malformed_upstream_response" })),
            ));
        };
        let groups: Vec<Value> = list.iter().map(passthrough_group).collect();
        let reported = get(&raw, "total_rows_groups")
            .and_then(Value::as_f64)
            .filter(|t| t.fract() == 0.0 && *t >= 0.0 && *t <= 9007199254740991.0)
            .map(|t| t as i64);
        let load_more = get(&raw, "load_more_groups").and_then(Value::as_str).map(str::to_string);
        let page = a.i64("page").unwrap_or(0);
        let has_more = match reported {
            Some(t) => page * GROUP_DIRECTORY_PAGE_SIZE + (groups.len() as i64) < t,
            None => !groups.is_empty() && load_more.as_deref().is_some_and(|s| !s.is_empty()),
        };
        let mut m = Map::new();
        let n = groups.len();
        m.insert("groups".into(), Value::Array(groups));
        m.insert(
            "meta".into(),
            json!({ "total": n, "reported_total": reported, "pages_fetched": 1, "complete": false, "has_more": has_more }),
        );
        if let Some(e) = get(&raw, "extras") {
            m.insert("extras".into(), e.clone());
        }
        if let Some(t) = reported {
            m.insert("total_rows_groups".into(), json!(t));
        }
        if get(&raw, "load_more_groups").is_some() {
            m.insert("load_more_groups".into(), load_more.map(Value::String).unwrap_or(Value::Null));
        }
        Ok(structured_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("list groups", &e)))
}

pub async fn get_group(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        let id = a.get("id");
        let name = a.str("name");
        if id.is_none() == name.is_none() {
            anyhow::bail!("Provide exactly one of id or name");
        }
        let path = match id {
            Some(i) => format!("/groups/by-id/{}.json", js_string(i)),
            None => format!("/groups/{}.json", encode_component(name.unwrap())),
        };
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(client.get(&path).await?))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("get group", &e)))
}

/// Parsed (zod shape-ordered) settings minus the excluded keys.
pub fn shape_ordered(name: &str, a: &Args, exclude: &[&str]) -> Map<String, Value> {
    let mut m = Map::new();
    let Some(props) = crate::catalog::entry(name)
        .and_then(|e| e.input_schema().get("properties"))
        .and_then(Value::as_object)
    else {
        return m;
    };
    for k in props.keys() {
        if exclude.contains(&k.as_str()) {
            continue;
        }
        if let Some(v) = a.raw(k) {
            m.insert(k.clone(), v.clone());
        }
    }
    m
}

fn spread(into: &mut Map<String, Value>, from: Option<&Value>) {
    if let Some(Value::Object(o)) = from {
        for (k, v) in o {
            into.insert(k.clone(), v.clone());
        }
    }
}

fn join_list(v: &Value) -> String {
    arr(Some(v))
        .iter()
        .map(js_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub async fn create_group(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) =
            require_admin(&ctx.site).or_else(|| require_write(&ctx.site, ctx.opts.allow_writes))
        {
            return Ok(e);
        }
        let mut group = shape_ordered(
            "discourse_create_group",
            a,
            &["owner_usernames", "usernames", "plugin_fields"],
        );
        spread(&mut group, a.raw("plugin_fields"));
        if let Some(o) = a.raw("owner_usernames") {
            group.insert("owner_usernames".into(), json!(join_list(o)));
        }
        if let Some(u) = a.raw("usernames") {
            group.insert("usernames".into(), json!(join_list(u)));
        }
        rate_limit("group", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post("/admin/groups.json", json!({ "group": group }))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("create group", &e)))
}

pub async fn update_group(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        let mut group = shape_ordered(
            "discourse_update_group",
            a,
            &["id", "update_existing_users", "plugin_fields"],
        );
        let plugin = a.raw("plugin_fields");
        if group.is_empty() && plugin.is_none() {
            anyhow::bail!("Provide at least one setting to update");
        }
        spread(&mut group, plugin);
        rate_limit("group", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut body = Map::new();
        body.insert("group".into(), Value::Object(group));
        if let Some(u) = a.raw("update_existing_users") {
            body.insert("update_existing_users".into(), json!(js_string(u)));
        }
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        Ok(json_response(
            client
                .put(&format!("/groups/{id}.json"), Value::Object(body))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("update group", &e)))
}

pub async fn delete_group(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) =
            require_admin(&ctx.site).or_else(|| require_write(&ctx.site, ctx.opts.allow_writes))
        {
            return Ok(e);
        }
        rate_limit("group", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        Ok(json_response(
            client
                .delete(&format!("/admin/groups/{id}.json"), None)
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("delete group", &e)))
}

pub async fn list_group_members(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let name = a.str("name").unwrap_or_default();
        let q = group_query(a, &["limit", "offset", "filter", "order", "asc"], &[]);
        Ok(json_response(
            client
                .get(&format!(
                    "/groups/{}/members.json{q}",
                    encode_component(name)
                ))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("list group members", &e)))
}

pub async fn list_group_membership_requests(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_authenticated(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let name = a.str("name").unwrap_or_default();
        let q = group_query(
            a,
            &["limit", "offset", "filter", "order", "asc"],
            &[("requesters", "true")],
        );
        Ok(json_response(
            client
                .get(&format!(
                    "/groups/{}/members.json{q}",
                    encode_component(name)
                ))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("list group membership requests", &e)))
}

/// members.ts makeMutationTool().
pub async fn member_mutation(ctx: &Ctx, a: &Args, tool: &str) -> R {
    let (kind, rest) = if let Some(r) = tool.strip_prefix("discourse_add_group_members_by_") {
        ("add members", r)
    } else if let Some(r) = tool.strip_prefix("discourse_remove_group_members_by_") {
        ("remove members", r)
    } else if let Some(r) = tool.strip_prefix("discourse_add_group_owners_by_") {
        ("add owners", r)
    } else if let Some(r) = tool.strip_prefix("discourse_remove_group_owners_by_") {
        ("remove owners", r)
    } else {
        anyhow::bail!("unknown group mutation {tool}");
    };
    let input_key = match rest {
        "username" => "usernames",
        "user_id" => "user_ids",
        _ => "user_emails",
    };
    let action = format!(
        "{kind} by {}",
        if rest == "email" {
            "account email".to_string()
        } else {
            rest.replacen('_', " ", 1)
        }
    );
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        let mut payload = Map::new();
        payload.insert(
            input_key.into(),
            json!(join_list(a.raw(input_key).unwrap_or(&Value::Null))),
        );
        if let Some(n) = a.raw("notify_users") {
            payload.insert("notify_users".into(), json!(js_string(n)));
        }
        rate_limit("group_membership", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        let data = match kind {
            "add members" => {
                client
                    .put(
                        &format!("/groups/{id}/members.json"),
                        Value::Object(payload),
                    )
                    .await?
            }
            "remove members" => {
                client
                    .delete(
                        &format!("/groups/{id}/members.json"),
                        Some(Value::Object(payload)),
                    )
                    .await?
            }
            "add owners" => {
                client
                    .put(&format!("/groups/{id}/owners.json"), Value::Object(payload))
                    .await?
            }
            _ => {
                client
                    .delete(
                        &format!("/admin/groups/{id}/owners.json"),
                        Some(Value::Object(payload)),
                    )
                    .await?
            }
        };
        Ok(json_response(data))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error(&action, &e)))
}

pub async fn invite_group_members_by_email(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("group_membership", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut body = Map::new();
        body.insert(
            "emails".into(),
            json!(join_list(a.raw("emails").unwrap_or(&Value::Null))),
        );
        if let Some(s) = a.raw("skip_email") {
            body.insert("skip_email".into(), json!(js_string(s)));
        }
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        Ok(json_response(
            client
                .put(&format!("/groups/{id}/members.json"), Value::Object(body))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("invite group members by email", &e)))
}

pub async fn handle_group_membership_request(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("group_membership", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut body = Map::new();
        body.insert(
            "user_id".into(),
            a.raw("user_id").cloned().unwrap_or(Value::Null),
        );
        if a.str("action") == Some("approve") {
            body.insert("accept".into(), json!(true));
        }
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        Ok(json_response(
            client
                .put(
                    &format!("/groups/{id}/handle_membership_request.json"),
                    Value::Object(body),
                )
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("handle group membership request", &e)))
}

pub async fn request_group_membership(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("group_membership", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let name = a.str("name").unwrap_or_default();
        let reason = a.str("reason").unwrap_or_default();
        Ok(json_response(
            client
                .post(
                    &format!("/groups/{}/request_membership.json", encode_component(name)),
                    json!({ "reason": reason }),
                )
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error("request group membership", &e)))
}

pub async fn join_or_leave_group(ctx: &Ctx, a: &Args, join: bool) -> R {
    let action = if join { "join group" } else { "leave group" };
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("group_membership", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let id = js_string(a.raw("id").unwrap_or(&Value::Null));
        let data = if join {
            client
                .put(&format!("/groups/{id}/join.json"), json!({}))
                .await?
        } else {
            client
                .delete(&format!("/groups/{id}/leave.json"), None)
                .await?
        };
        Ok(json_response(data))
    }
    .await;
    Ok(res.unwrap_or_else(|e| group_error(action, &e)))
}

pub async fn list_group_posts(ctx: &Ctx, a: &Args) -> R {
    let group_name = a.str("group_name").unwrap_or_default().to_string();
    if a.get("before_post_id").is_some() && a.get("before").is_some() {
        return Ok(json_error(
            "Choose only one group-post cursor",
            Some(json!({ "code": "invalid_parameters" })),
        ));
    }
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let mut p = Params::new();
        for k in ["before_post_id", "before", "category_id"] {
            if let Some(v) = a.get(k).filter(|v| v.as_str() != Some("")) {
                p.set(k, js_string(v));
            }
        }
        let q = p.encode();
        let path = format!("/groups/{}/posts.json{}", encode_component(&group_name), if q.is_empty() { q } else { format!("?{q}") });
        let data = paced_get(&base, &client, &path).await?;
        let upstream = arr(get(&data, "posts"));
        let categories: Vec<Value> = arr(get(&data, "categories"))
            .iter()
            .map(|c| {
                json!({
                    "id": coal_or(&[get(c, "id")], Value::Null),
                    "name": coal_or(&[get(c, "name")], Value::Null),
                    "slug": coal_or(&[get(c, "slug")], Value::Null),
                })
            })
            .collect();
        let next = upstream.last().map(|p| coal_or(&[get(p, "id")], Value::Null)).unwrap_or(Value::Null);
        Ok(json_response(json!({
            "posts": upstream.iter().map(|p| project_post(p, ctx.max_read(), false)).collect::<Vec<_>>(),
            "categories": categories,
            "meta": { "fixed_page_size": 20, "returned": upstream.len(), "has_more": null, "page_was_full": upstream.len() == 20, "next_before_post_id": next },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        upstream_error(&format!("Failed to list posts for group {group_name}"), &e)
    }))
}
