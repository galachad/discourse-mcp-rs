//! MCP resources (resources/registry.ts, data_explorer.ts, ai_custom_tools.ts)
//! and the `sql_query` prompt (prompts/*.ts).

use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::directories::*;
use crate::js::*;
use crate::resp::{json_text, require_admin};

pub const GUIDE_URI: &str = "discourse://ai/custom-tools/authoring-guide";

/// The static resource list, in registration order.
pub fn list(ctx: &Ctx) -> Vec<Value> {
    let mut out = vec![
        json!({"uri": "discourse://site/categories", "name": "site_categories", "description": "DEPRECATED compatibility resource. Use discourse_list_categories (opt-in administration toolset) for the canonical structured directory. Lists categories with hierarchy (parent_category_id; legacy pid), optional permissions (perms), counts, and truthful completeness metadata."}),
        json!({"uri": "discourse://site/tags", "name": "site_tags", "description": "List all tags with usage counts. Returns empty if tags are disabled."}),
        json!({"uri": "discourse://site/groups", "name": "site_groups", "description": "DEPRECATED compatibility resource. Use discourse_list_groups (opt-in groups toolset) for the canonical structured directory. Lists all visible groups with visibility and interaction levels plus truthful completeness metadata."}),
        json!({"uri": "discourse://chat/channels", "name": "chat_channels", "description": "List all public chat channels with id, title, slug, status, members_count, and description."}),
        json!({"uri": "discourse://user/chat-channels", "name": "user_chat_channels", "description": "List user's chat channels (public + DMs) with unread/mention counts. Requires authentication."}),
        json!({"uri": "discourse://user/drafts", "name": "user_drafts", "description": "List user's drafts with draft_key, sequence, title, category_id, created_at, and reply_preview. Requires authentication."}),
        json!({"uri": "discourse://explorer/schema", "name": "explorer_schema", "description": "Database schema (core tables). Format: col, col:int, col:ts, col*, col>fk_table. No type = text. Use explorer_schema_tables for all/specific tables."}),
        json!({"uri": "discourse://explorer/queries", "name": "explorer_queries", "description": "Saved Data Explorer queries (30/page, by last used). Shows id, name, description. Use explorer_queries_page for other pages."}),
    ];
    if guide_enabled(ctx) {
        out.push(json!({"uri": GUIDE_URI, "name": "ai_custom_tools_authoring_guide", "title": "Discourse AI Custom Tool Authoring Guide", "description": "Authoritative selected-site JavaScript preamble and minimal MiniRacer tool template. Admin-only; intended for assistant authoring context.", "mimeType": "text/javascript"}));
    }
    out
}

fn guide_enabled(ctx: &Ctx) -> bool {
    ctx.opts
        .toolsets
        .as_ref()
        .map(|t| t.iter().any(|s| s == "ai_custom_tools"))
        .unwrap_or(false)
}

pub fn templates() -> Vec<Value> {
    vec![
        json!({"name": "explorer_schema_tables", "uriTemplate": "discourse://explorer/schema/{tables}", "description": "Database schema for specific tables. Use 'all' for all tables, or comma-separated names (e.g., 'users,topics,posts')."}),
        json!({"name": "explorer_queries_page", "uriTemplate": "discourse://explorer/queries/{page}", "description": "Saved Data Explorer queries - specific page number."}),
    ]
}

pub enum ReadError {
    NotFound,
    Internal(String),
}

fn content(uri: &str, mime: &str, text: String) -> Value {
    json!({ "contents": [{ "uri": uri, "mimeType": mime, "text": text }] })
}

fn json_content(uri: &str, v: &Value) -> Value {
    content(uri, "application/json", json_text(v))
}

/// Read a resource; returns the `ReadResourceResult` JSON.
pub async fn read(ctx: &Ctx, uri: &str) -> Result<Value, ReadError> {
    let internal = |e: anyhow::Error| ReadError::Internal(e.to_string());
    match uri {
        "discourse://site/categories" => Ok(categories(ctx, uri).await),
        "discourse://site/groups" => Ok(groups(ctx, uri).await),
        "discourse://site/tags" => {
            let (_, client) = ctx.site.ensure_selected().map_err(internal)?;
            let v = match client.get("/tags.json").await {
                Ok(data) => {
                    let tags: Vec<Value> =
                        arr(get(&data, "tags")).iter().map(transform_tag).collect();
                    json!({ "tags": tags, "meta": { "total": tags.len() } })
                }
                Err(_) => json!({ "tags": [], "meta": { "total": 0 } }),
            };
            Ok(json_content(uri, &v))
        }
        "discourse://chat/channels" => {
            let (_, client) = ctx.site.ensure_selected().map_err(internal)?;
            let v = match client.get("/chat/api/channels").await {
                Ok(data) => {
                    let ch: Vec<Value> = arr(get(&data, "channels"))
                        .iter()
                        .map(transform_chat_channel)
                        .collect();
                    json!({ "channels": ch, "meta": { "total": ch.len() } })
                }
                Err(e) => {
                    ctx.logger
                        .error(&format!("Failed to fetch chat channels: {e}"));
                    json!({ "channels": [], "meta": { "total": 0 } })
                }
            };
            Ok(json_content(uri, &v))
        }
        "discourse://user/chat-channels" => {
            let (_, client) = ctx.site.ensure_selected().map_err(internal)?;
            let v = match client.get("/chat/api/me/channels").await {
                Ok(data) => {
                    let tracking = or([get(&data, "tracking"), Some(&json!({}))]);
                    let p: Vec<Value> = arr(get(&data, "public_channels"))
                        .iter()
                        .map(|c| transform_user_chat_channel(c, &tracking))
                        .collect();
                    let d: Vec<Value> = arr(get(&data, "direct_message_channels"))
                        .iter()
                        .map(|c| transform_user_chat_channel(c, &tracking))
                        .collect();
                    let total = p.len() + d.len();
                    json!({ "public_channels": p, "dm_channels": d, "meta": { "total": total } })
                }
                Err(e) => {
                    ctx.logger
                        .error(&format!("Failed to fetch user chat channels: {e}"));
                    json!({ "public_channels": [], "dm_channels": [], "meta": { "total": 0 } })
                }
            };
            Ok(json_content(uri, &v))
        }
        "discourse://user/drafts" => {
            let (_, client) = ctx.site.ensure_selected().map_err(internal)?;
            let v = match client.get("/drafts.json").await {
                Ok(data) => {
                    let d: Vec<Value> = arr(get(&data, "drafts"))
                        .iter()
                        .map(transform_draft)
                        .collect();
                    json!({ "drafts": d, "meta": { "total": d.len() } })
                }
                Err(e) => {
                    ctx.logger.error(&format!("Failed to fetch drafts: {e}"));
                    json!({ "drafts": [], "meta": { "total": 0 } })
                }
            };
            Ok(json_content(uri, &v))
        }
        "discourse://explorer/schema" => explorer_schema(ctx, uri, None).await,
        "discourse://explorer/queries" => explorer_queries(ctx, uri, 1).await,
        GUIDE_URI if guide_enabled(ctx) => {
            if require_admin(&ctx.site).is_some() {
                return Err(ReadError::Internal(
                    "Selected-site admin API credentials are required to read this resource."
                        .into(),
                ));
            }
            match crate::tools::ai_custom::load_live_guide(ctx).await {
                Ok(text) => Ok(content(uri, "text/javascript", text)),
                Err(e) => Err(ReadError::Internal(format!(
                    "Failed to load the live empty_tool preamble: {e}"
                ))),
            }
        }
        _ => {
            if let Some(t) = uri.strip_prefix("discourse://explorer/schema/") {
                let decoded = percent_encoding::percent_decode_str(t)
                    .decode_utf8_lossy()
                    .to_string();
                return explorer_schema(ctx, uri, Some(decoded)).await;
            }
            if let Some(p) = uri.strip_prefix("discourse://explorer/queries/") {
                let digits: String = p
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '+')
                    .collect();
                let page = digits.parse::<i64>().ok().filter(|n| *n != 0).unwrap_or(1);
                return explorer_queries(ctx, uri, page).await;
            }
            Err(ReadError::NotFound)
        }
    }
}

async fn categories(ctx: &Ctx, uri: &str) -> Value {
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let dir = fetch_all_categories(
            &client,
            ctx.site.auth_type(None) != "none",
            None,
            &TraversalOptions::default(),
        )
        .await?;
        if dir.meta.get("truncated_reason") == Some(&json!("upstream_error"))
            && dir
                .meta
                .get("error")
                .and_then(Value::as_str)
                .map(|e| e.starts_with("Malformed"))
                .unwrap_or(false)
        {
            anyhow::bail!("{}", dir.meta["error"].as_str().unwrap_or_default());
        }
        let mut by_id: Vec<Value> = dir.categories.clone();
        let ids: Vec<Value> = dir.categories.iter().map(|c| c["id"].clone()).collect();
        for chunk in ids.chunks(50) {
            let q: Vec<String> = chunk
                .iter()
                .map(|id| format!("ids[]={}", encode_component(&js_string(id))))
                .collect();
            match client
                .get_cached(
                    &format!(
                        "/categories/find.json?include_permissions=true&{}",
                        q.join("&")
                    ),
                    30_000,
                )
                .await
            {
                Ok(found) => {
                    for raw in arr(get(&found, "categories")) {
                        let cat = match transform_category(raw) {
                            Ok(c) => c,
                            Err(m) => {
                                ctx.logger
                                    .error(&format!("Failed to enrich category permissions: {m}"));
                                break;
                            }
                        };
                        if let Some(existing) = by_id.iter_mut().find(|c| c["id"] == cat["id"]) {
                            if let Some(p) = cat.get("perms") {
                                existing
                                    .as_object_mut()
                                    .unwrap()
                                    .insert("perms".into(), p.clone());
                            }
                        }
                    }
                }
                Err(e) => ctx
                    .logger
                    .error(&format!("Failed to enrich category permissions: {e}")),
            }
        }
        Ok(json!({ "categories": by_id, "meta": dir.meta }))
    }
    .await;
    match res {
        Ok(v) => json_content(uri, &v),
        Err(e) => {
            ctx.logger
                .error(&format!("Failed to fetch categories: {e}"));
            json_content(
                uri,
                &json!({ "error": "Failed to fetch category directory", "code": "upstream_error" }),
            )
        }
    }
}

async fn groups(ctx: &Ctx, uri: &str) -> Value {
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let dir = fetch_all_groups(&client, &TraversalOptions::default()).await?;
        if dir.meta.get("truncated_reason") == Some(&json!("upstream_error"))
            && dir
                .meta
                .get("error")
                .and_then(Value::as_str)
                .map(|e| e.starts_with("Malformed"))
                .unwrap_or(false)
        {
            anyhow::bail!("{}", dir.meta["error"].as_str().unwrap_or_default());
        }
        let mut m = serde_json::Map::new();
        m.insert(
            "groups".into(),
            Value::Array(dir.groups.iter().map(transform_group).collect()),
        );
        m.insert("meta".into(), dir.meta.clone());
        insert_some(&mut m, "extras", dir.extras.clone());
        insert_some(
            &mut m,
            "total_rows_groups",
            dir.total_rows_groups.map(|t| json!(t)),
        );
        insert_some(&mut m, "load_more_groups", dir.load_more_groups.clone());
        Ok(Value::Object(m))
    }
    .await;
    match res {
        Ok(v) => json_content(uri, &v),
        Err(e) => {
            ctx.logger.error(&format!("Failed to fetch groups: {e}"));
            json_content(
                uri,
                &json!({ "error": "Failed to fetch group directory", "code": "upstream_error" }),
            )
        }
    }
}

const CORE_TABLES: &[&str] = &[
    "users",
    "user_emails",
    "user_profiles",
    "user_stats",
    "user_actions",
    "topics",
    "posts",
    "categories",
    "tags",
    "topic_tags",
    "groups",
    "group_users",
    "notifications",
    "uploads",
    "badges",
    "user_badges",
    "bookmarks",
    "likes",
    "post_actions",
    "topic_views",
];

fn minimal_type(t: &str) -> String {
    let t = t.to_lowercase();
    if t.contains("char") || t == "text" || t == "citext" {
        return String::new();
    }
    let s = match t.as_str() {
        "integer" | "int" | "bigint" | "smallint" | "int4" | "int8" | "int2" => "int",
        _ if t.contains("timestamp") || t == "timestamptz" => "ts",
        "boolean" | "bool" => "bool",
        "json" | "jsonb" => "json",
        "date" => "date",
        "numeric" | "decimal" | "real" | "double precision" | "float4" | "float8" => "num",
        "bytea" => "bytes",
        "uuid" => "uuid",
        "inet" | "cidr" => "ip",
        "interval" => "interval",
        _ => return slice_chars(&t, 8),
    };
    s.to_string()
}

fn admin_error_message(ctx: &Ctx) -> Option<String> {
    require_admin(&ctx.site).map(|e| {
        let text = e["content"][0]["text"].as_str().unwrap_or("");
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "Admin API key required".into())
    })
}

async fn explorer_schema(ctx: &Ctx, uri: &str, tables: Option<String>) -> Result<Value, ReadError> {
    if let Some(m) = admin_error_message(ctx) {
        return Ok(content(uri, "text/plain", format!("Error: {m}")));
    }
    let (_, client) = ctx
        .site
        .ensure_selected()
        .map_err(|e| ReadError::Internal(e.to_string()))?;
    let data = match client
        .get_cached("/admin/plugins/explorer/schema.json", 60_000)
        .await
    {
        Ok(d) => d,
        Err(e) => {
            ctx.logger
                .error(&format!("Failed to fetch explorer schema: {e}"));
            return Ok(content(
                uri,
                "text/plain",
                format!("Error: Failed to fetch schema: {e}"),
            ));
        }
    };
    enum Sel {
        All,
        Set(Vec<String>),
    }
    let mut explicit = false;
    let normalized = tables.as_deref().map(str::trim).unwrap_or("");
    let core = || Sel::Set(CORE_TABLES.iter().map(|s| s.to_string()).collect());
    let sel = if normalized.is_empty() {
        core()
    } else if normalized.to_lowercase() == "all" {
        explicit = true;
        Sel::All
    } else {
        let set: Vec<String> = normalized
            .split(',')
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if set.is_empty() {
            core()
        } else {
            explicit = true;
            Sel::Set(set)
        }
    };
    let obj = data.as_object().cloned().unwrap_or_default();
    let mut names: Vec<&String> = obj.keys().collect();
    names.sort();
    let mut lines = Vec::new();
    for name in names {
        if let Sel::Set(s) = &sel {
            if !s.contains(&name.to_lowercase()) {
                continue;
            }
        }
        let Some(cols) = obj[name].as_array() else {
            continue;
        };
        let defs: Vec<String> = cols
            .iter()
            .map(|c| {
                let n = js_string(&or([
                    get(c, "column_name"),
                    get(c, "name"),
                    Some(&json!("?")),
                ]));
                let mut suffix = String::new();
                if n != "id" {
                    let t = minimal_type(&js_string(&or([
                        get(c, "data_type"),
                        get(c, "type"),
                        Some(&json!("")),
                    ])));
                    if !t.is_empty() {
                        suffix.push_str(&format!(":{t}"));
                    }
                }
                if truthy_opt(get(c, "sensitive")) {
                    suffix.push('*');
                }
                if let Some(fk) = or_opt(&[get(c, "fkey_info"), get(c, "fkey")])
                    .and_then(|v| v.as_str().map(str::to_string))
                {
                    if !fk.is_empty() {
                        suffix.push_str(&format!(">{}", fk.split('.').next().unwrap_or("")));
                    }
                }
                format!("{n}{suffix}")
            })
            .collect();
        lines.push(format!("{name}: {}", defs.join(", ")));
    }
    let total = obj.len();
    let count = lines.len();
    let legend = "| id = PK, no type = text, :int :ts :bool :json | * = sensitive, >t = fkey\n\n";
    let header = match sel {
        Sel::All => format!("-- All {total} tables {legend}"),
        _ if explicit => format!("-- {count} tables {legend}"),
        _ => format!("-- Core tables ({count}/{total}) {legend}"),
    };
    Ok(content(uri, "text/plain", header + &lines.join("\n")))
}

fn truncate_clean(s: &str, max: usize) -> String {
    let re = regex::Regex::new(r"\s+").unwrap();
    let cleaned = re.replace_all(s, " ").trim().to_string();
    if char_len(&cleaned) <= max {
        cleaned
    } else {
        format!("{}...", slice_chars(&cleaned, max - 3))
    }
}

async fn explorer_queries(ctx: &Ctx, uri: &str, page: i64) -> Result<Value, ReadError> {
    if let Some(m) = admin_error_message(ctx) {
        return Ok(content(uri, "text/plain", format!("Error: {m}")));
    }
    let (_, client) = ctx
        .site
        .ensure_selected()
        .map_err(|e| ReadError::Internal(e.to_string()))?;
    let data = match client
        .get_cached("/admin/plugins/explorer/queries.json", 30_000)
        .await
    {
        Ok(d) => d,
        Err(e) => {
            ctx.logger
                .error(&format!("Failed to fetch explorer queries: {e}"));
            return Ok(content(
                uri,
                "text/plain",
                format!("Error: Failed to fetch queries: {e}"),
            ));
        }
    };
    let mut qs: Vec<Value> = arr(get(&data, "queries")).to_vec();
    let ts = |q: &Value| {
        get(q, "last_run_at")
            .filter(|v| truthy(v))
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp_millis())
    };
    qs.sort_by(|a, b| {
        match (
            truthy_opt(get(a, "last_run_at")),
            truthy_opt(get(b, "last_run_at")),
        ) {
            (false, false) => std::cmp::Ordering::Equal,
            (false, true) => std::cmp::Ordering::Greater,
            (true, false) => std::cmp::Ordering::Less,
            _ => ts(b).unwrap_or(0).cmp(&ts(a).unwrap_or(0)),
        }
    });
    if qs.is_empty() {
        return Ok(content(uri, "text/plain", "-- No queries found".into()));
    }
    let total_pages = qs.len().div_ceil(30) as i64;
    let safe = page.clamp(1, total_pages);
    let start = ((safe - 1) * 30) as usize;
    let lines: Vec<String> = qs[start..(start + 30).min(qs.len())]
        .iter()
        .map(|q| {
            let name = js_string(&or_else(get(q, "name"), json!("(unnamed)")));
            let desc = match get(q, "description").filter(|d| truthy(d)) {
                Some(d) => format!(" - {}", truncate_clean(&js_string(d), 80)),
                None => String::new(),
            };
            format!("{}: {name}{desc}", js_string(&nul(get(q, "id"))))
        })
        .collect();
    let mut header = format!(
        "-- Queries ({} total, p{safe}/{total_pages}, by last used)\n",
        qs.len()
    );
    if safe < total_pages {
        header.push_str(&format!(
            "-- Next: discourse://explorer/queries/{}\n",
            safe + 1
        ));
    }
    header.push('\n');
    Ok(content(uri, "text/plain", header + &lines.join("\n")))
}

// ---- prompts ----

pub fn prompts() -> Vec<Value> {
    vec![json!({
        "name": "sql_query",
        "description": "Guided workflow for database queries: discover schema, write SQL, run queries via Data Explorer",
        "arguments": [{ "name": "goal", "description": "What you want to learn from the data", "required": false }]
    })]
}

pub fn get_prompt(name: &str, args: Option<&serde_json::Map<String, Value>>) -> Option<Value> {
    if name != "sql_query" {
        return None;
    }
    let goal = args
        .and_then(|a| a.get("goal"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("Explore the database");
    let text = include_str!("../assets/sql_query_prompt.md").replace("@@GOAL@@", goal);
    Some(json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": text } }] }))
}
