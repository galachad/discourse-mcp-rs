//! Discourse AI admin tools: shared helpers (discourse_ai/common.ts), agents
//! (ai_agents/*) and feature configuration (ai_features/*).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::admin::{is_blocked_setting, normalize_for_comparison, validate_setting_value};
use super::args::Args;
use super::groups::shape_ordered;
use crate::ctx::Ctx;
use crate::http::{HttpClient, http_error};
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

pub const AI_AGENTS_BASE: &str = "/admin/plugins/discourse-ai/ai-agents";
pub const AI_TOOLS_BASE: &str = "/admin/plugins/discourse-ai/ai-tools";
pub const AI_FEATURES_BASE: &str = "/admin/plugins/discourse-ai/ai-features";

pub fn require_ai_admin(ctx: &Ctx) -> Option<Out> {
    require_admin(&ctx.site)
}

pub fn require_ai_admin_write(ctx: &Ctx) -> Option<Out> {
    require_admin(&ctx.site).or_else(|| require_write(&ctx.site, ctx.opts.allow_writes))
}

fn detail_text(d: &Value) -> String {
    match d {
        Value::String(s) => s.clone(),
        other => json_text(other),
    }
}

/// `aiAdminError(action, error)`.
pub fn ai_admin_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(h) = http_error(e) {
        let details = coal_nn(&[get(&h.body, "errors"), get(&h.body, "error")]);
        if let Some(d) = details.filter(truthy) {
            let message = match &d {
                Value::Array(items) => items.iter().map(detail_text).collect::<Vec<_>>().join("; "),
                other => detail_text(other),
            };
            return json_error(
                format!("Failed to {action}: {message}"),
                Some(json!({ "status": h.status })),
            );
        }
        if h.status == 401 || h.status == 403 {
            return json_error(
                format!(
                    "Failed to {action}: selected credentials are not authorized for this admin operation"
                ),
                Some(json!({ "status": h.status })),
            );
        }
        if h.status == 404 {
            return json_error(
                format!(
                    "Failed to {action}: item not found, Discourse AI is unavailable, or the API key is not authorized"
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

pub fn strip_secret_bindings(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(strip_secret_bindings).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| k.as_str() != "secret_bindings")
                .map(|(k, v)| (k.clone(), strip_secret_bindings(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn delete_success(kind: &str, id: &Value) -> Value {
    json!({ "success": true, "deleted": true, "kind": kind, "id": id })
}

fn id_str(a: &Args) -> String {
    a.get("id").map(js_string).unwrap_or_default()
}

fn plain_error(m: impl Into<String>) -> anyhow::Error {
    anyhow::anyhow!(m.into())
}

// ---------------------------------------------------------------- agents

fn concise_text(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) => {
            if utf16_len(s) <= 180 {
                json!(s)
            } else {
                json!(format!("{}…", utf16_slice(s, 179)))
            }
        }
        other => nul(other),
    }
}

fn arr_or_empty(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Array(_)) => v.cloned().unwrap(),
        _ => json!([]),
    }
}

fn len_of(v: Option<&Value>) -> usize {
    v.and_then(Value::as_array).map(|a| a.len()).unwrap_or(0)
}

fn pick(item: &Value, keys: &[&str]) -> Value {
    let mut m = Map::new();
    for k in keys {
        insert_some(&mut m, k, get(item, k).cloned());
    }
    Value::Object(m)
}

pub fn slim_agent_index(raw: &Value) -> Value {
    let agents = arr(get(raw, "ai_agents"));
    let meta = match get(raw, "meta") {
        Some(m) if m.is_object() || m.is_array() => m.clone(),
        _ => json!({}),
    };
    let list: Vec<Value> = agents
        .iter()
        .map(|agent| {
            let mut m = Map::new();
            insert_some(&mut m, "id", get(agent, "id").cloned());
            insert_some(&mut m, "name", get(agent, "name").cloned());
            m.insert(
                "description".into(),
                concise_text(get(agent, "description")),
            );
            if matches!(get(agent, "description"), Some(Value::String(s)) if utf16_len(s) > 180) {
                m.insert("description_truncated".into(), json!(true));
            }
            insert_some(&mut m, "enabled", get(agent, "enabled").cloned());
            insert_some(&mut m, "system", get(agent, "system").cloned());
            insert_some(&mut m, "priority", get(agent, "priority").cloned());
            m.insert(
                "default_llm_id".into(),
                coal_or(&[get(agent, "default_llm_id")], Value::Null),
            );
            m.insert(
                "user_id".into(),
                coal_or(
                    &[
                        get(agent, "user_id"),
                        get(agent, "user").and_then(|u| get(u, "id")),
                    ],
                    Value::Null,
                ),
            );
            m.insert(
                "allowed_group_ids".into(),
                arr_or_empty(get(agent, "allowed_group_ids")),
            );
            m.insert("tool_count".into(), json!(len_of(get(agent, "tools"))));
            m.insert(
                "mcp_server_count".into(),
                json!(len_of(get(agent, "mcp_server_ids"))),
            );
            m.insert(
                "subagent_count".into(),
                json!(len_of(get(agent, "subagent_ids"))),
            );
            m.insert(
                "features".into(),
                Value::Array(
                    arr(get(agent, "features"))
                        .iter()
                        .map(|f| pick(f, &["id", "module_name", "name"]))
                        .collect(),
                ),
            );
            Value::Object(m)
        })
        .collect();
    let tools: Vec<Value> = arr(get(&meta, "tools"))
        .iter()
        .map(|t| {
            let mut m = Map::new();
            insert_some(&mut m, "id", get(t, "id").cloned());
            insert_some(&mut m, "name", get(t, "name").cloned());
            if get(t, "native") == Some(&json!(true)) {
                m.insert("native".into(), json!(true));
            }
            insert_some(&mut m, "token_count", get(t, "token_count").cloned());
            Value::Object(m)
        })
        .collect();
    let total = list.len();
    json!({
        "ai_agents": list,
        "meta": {
            "tools": tools,
            "llms": arr(get(&meta, "llms")).iter().map(|l| pick(l, &["id", "name", "vision_enabled", "supported_native_tools"])).collect::<Vec<_>>(),
            "mcp_servers": arr(get(&meta, "mcp_servers")).iter().map(|s| pick(s, &["id", "name", "tool_count", "last_health_status"])).collect::<Vec<_>>(),
            "settings": coal_or(&[get(&meta, "settings")], json!({})),
        },
        "total": total,
        "detail_tool": "discourse_ai_get_agent",
    })
}

pub async fn list_agents(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin(ctx) {
        return Ok(e);
    }
    let full = a.str("view") == Some("full");
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let raw = client.get(&format!("{AI_AGENTS_BASE}.json")).await?;
        Ok(json_response(if full {
            raw
        } else {
            slim_agent_index(&raw)
        }))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("list AI agents", &e)))
}

pub async fn get_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .get(&format!("{AI_AGENTS_BASE}/{}/edit.json", id_str(a)))
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("get AI agent", &e)))
}

pub async fn create_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let payload = shape_ordered("discourse_ai_create_agent", a, &[]);
    let res: anyhow::Result<Out> = async {
        rate_limit("ai-agent-create", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post(
                    &format!("{AI_AGENTS_BASE}.json"),
                    json!({ "ai_agent": payload }),
                )
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("create AI agent", &e)))
}

pub async fn update_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let id = id_str(a);
    let mut payload = shape_ordered("discourse_ai_update_agent", a, &["id"]);
    if payload.is_empty() {
        return Ok(json_error(
            "Provide at least one agent field to update",
            None,
        ));
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let preserve_rag = !payload.contains_key("rag_uploads");
        let preserve_mcp = payload.contains_key("mcp_server_ids") && !payload.contains_key("mcp_server_tool_names");
        if preserve_rag || preserve_mcp {
            let current = client.get(&format!("{AI_AGENTS_BASE}/{id}/edit.json")).await?;
            let Some(agent) = get(&current, "ai_agent").filter(|v| truthy(v)) else {
                return Ok(json_error(
                    "Could not read current agent configuration; refusing to update because the partial update could be destructive",
                    None,
                ));
            };
            if preserve_rag {
                let Some(Value::Array(ups)) = get(agent, "rag_uploads") else {
                    return Ok(json_error(
                        "Could not read current agent RAG uploads; refusing to update because Discourse would clear them",
                        None,
                    ));
                };
                let ids: Vec<Value> = ups.iter().map(|u| get(u, "id").cloned().unwrap_or(Value::Null)).collect();
                if ids.iter().any(|i| !is_integer(Some(i)) || i.as_f64().unwrap_or(0.0) <= 0.0) {
                    return Ok(json_error("Current agent returned invalid RAG upload IDs; refusing to update", None));
                }
                payload.insert("rag_uploads".into(), Value::Array(ids.into_iter().map(|i| json!({ "id": i })).collect()));
            }
            if preserve_mcp {
                match get(agent, "mcp_server_tool_names") {
                    Some(n @ Value::Object(_)) => {
                        payload.insert("mcp_server_tool_names".into(), n.clone());
                    }
                    _ => {
                        return Ok(json_error(
                            "Could not read current MCP server tool selections; refusing to update because Discourse would clear them",
                            None,
                        ));
                    }
                }
            }
        }
        rate_limit("ai-agent-update", 1000).await;
        Ok(json_response(client.put(&format!("{AI_AGENTS_BASE}/{id}.json"), json!({ "ai_agent": payload })).await?))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("update AI agent", &e)))
}

pub async fn delete_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        rate_limit("ai-agent-delete", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        client
            .delete(&format!("{AI_AGENTS_BASE}/{}.json", id_str(a)), None)
            .await?;
        Ok(json_response(delete_success(
            "agent",
            a.get("id").unwrap_or(&Value::Null),
        )))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("delete AI agent", &e)))
}

pub async fn create_agent_user(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        rate_limit("ai-agent-user", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post(
                    &format!("{AI_AGENTS_BASE}/{}/create-user.json", id_str(a)),
                    json!({}),
                )
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("create AI agent user", &e)))
}

pub async fn export_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let data = client
            .get(&format!("{AI_AGENTS_BASE}/{}/export.json", id_str(a)))
            .await?;
        Ok(json_response(strip_secret_bindings(&data)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("export AI agent", &e)))
}

pub async fn import_agent(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let force = a.flag("force");
    if force && !a.flag("confirm_force") {
        return Ok(json_error(
            "force=true requires confirm_force=true because it can overwrite the agent and embedded custom tools",
            None,
        ));
    }
    let res: anyhow::Result<Out> = async {
        rate_limit("ai-agent-import", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut body = into_map(a.get("bundle").cloned().unwrap_or(json!({})));
        body.insert("force".into(), json!(force));
        Ok(json_response(
            client
                .post(
                    &format!("{AI_AGENTS_BASE}/import.json"),
                    Value::Object(body),
                )
                .await?,
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("import AI agent", &e)))
}

// ---------------------------------------------------------------- features

static MODULE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]+$").unwrap());

pub fn feature_modules(index: &Value) -> Vec<Value> {
    match index {
        Value::Array(items) => items.clone(),
        Value::Object(_) => arr(get(index, "ai_features")).to_vec(),
        _ => vec![],
    }
}

async fn resolve_feature_module(client: &HttpClient, module_id: &Value) -> anyhow::Result<Value> {
    let index = client.get(&format!("{AI_FEATURES_BASE}.json")).await?;
    let wanted = js_string(module_id);
    let module = feature_modules(&index)
        .into_iter()
        .find(|m| js_string(&nul(get(m, "id"))) == wanted)
        .ok_or_else(|| {
            plain_error(format!(
                "AI feature module '{wanted}' was not found or is not visible"
            ))
        })?;
    match get(&module, "module_name") {
        Some(Value::String(s)) if MODULE_NAME.is_match(s) => Ok(module),
        _ => Err(plain_error("Feature module returned an unsafe module_name")),
    }
}

struct FeatureConfig {
    module: Value,
    area: String,
    settings: Vec<Value>,
    blocked: Vec<Value>,
}

impl FeatureConfig {
    fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("module".into(), self.module.clone());
        m.insert("area".into(), json!(self.area));
        m.insert("settings".into(), Value::Array(self.settings.clone()));
        m.insert(
            "blocked_settings".into(),
            Value::Array(self.blocked.clone()),
        );
        m
    }
    fn module_name(&self) -> String {
        coal_nn(&[get(&self.module, "module_name")])
            .map(|v| js_string(&v))
            .unwrap_or_default()
    }
}

async fn fetch_feature_config(
    client: &HttpClient,
    module_id: &Value,
) -> anyhow::Result<FeatureConfig> {
    let module = resolve_feature_module(client, module_id).await?;
    let area = format!("ai-features/{}", js_string(&module["module_name"]));
    let mut q = Params::new();
    q.set("filter_area", area.clone());
    let mid = js_string(&nul(get(&module, "id")));
    let p1 = format!("{AI_FEATURES_BASE}/{mid}/edit.json");
    let p2 = format!("/admin/config/site_settings.json?{}", q.encode());
    let detail = client.get(&p1).await?;
    let settings_raw = client.get(&p2).await?;
    let all = arr(get(&settings_raw, "site_settings")).to_vec();
    let blocked = all
        .iter()
        .filter(|s| is_blocked_setting(s))
        .map(|s| {
            let mut m = Map::new();
            insert_some(&mut m, "setting", get(s, "setting").cloned());
            m.insert(
                "reason".into(),
                json!("Credential/secret settings are outside this tool's scope"),
            );
            Value::Object(m)
        })
        .collect();
    let settings = all.into_iter().filter(|s| !is_blocked_setting(s)).collect();
    Ok(FeatureConfig {
        module: coal_or(&[Some(&detail)], module),
        area,
        settings,
        blocked,
    })
}

fn routing_guidance(name: &str) -> Option<&'static str> {
    match name {
        "bot" => Some(
            "Bot agent membership is derived from agent mention/chat/PM permissions; change those with discourse_ai_update_agent. Other exact-area bot settings remain editable here.",
        ),
        "spam" => Some(
            "Spam configuration uses the dedicated Discourse AI spam API and is outside this toolset.",
        ),
        "automation_reports" | "automation_triage" => Some(
            "Automation assignments live in Discourse Automation records and are outside this toolset.",
        ),
        _ => None,
    }
}

fn scalar_string(v: &Value) -> String {
    match v {
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join("|"),
        other => js_string(other),
    }
}

fn build_bulk_update(
    config: &FeatureConfig,
    changes: &Map<String, Value>,
    original: Option<&Map<String, Value>>,
) -> anyhow::Result<Value> {
    let mut defs: Map<String, Value> = Map::new();
    for s in &config.settings {
        defs.insert(js_string(&nul(get(s, "setting"))), s.clone());
    }
    let mut settings = Map::new();
    for (name, value) in changes {
        let Some(def) = defs.get(name) else {
            return Err(plain_error(format!(
                "Setting '{name}' is not editable in exact area '{}'",
                config.area
            )));
        };
        if let Some(v) = validate_setting_value(def, value) {
            return Err(plain_error(v));
        }
        if let Some(o) = original
            && let Some(ov) = o.get(name)
            && normalize_for_comparison(Some(ov)) != normalize_for_comparison(get(def, "value"))
        {
            return Err(plain_error(format!(
                "Setting '{name}' changed since it was read; refresh the feature config before updating"
            )));
        }
        settings.insert(name.clone(), json!({ "value": scalar_string(value) }));
    }
    if let Some(o) = original {
        for name in o.keys() {
            if !changes.contains_key(name) {
                return Err(plain_error(format!(
                    "original_values contains '{name}', which is not being updated"
                )));
            }
        }
    }
    Ok(json!({ "settings": settings }))
}

pub async fn list_features(ctx: &Ctx, _a: &Args) -> R {
    if let Some(e) = require_ai_admin(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let raw = client.get(&format!("{AI_FEATURES_BASE}.json")).await?;
        Ok(json_response(
            json!({ "ai_features": feature_modules(&raw) }),
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("list AI features", &e)))
}

pub async fn get_feature_config(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let config =
            fetch_feature_config(&client, a.get("module_id").unwrap_or(&Value::Null)).await?;
        let mut m = config.to_map();
        if let Some(g) = routing_guidance(&config.module_name()) {
            m.insert("routing_guidance".into(), json!(g));
        }
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("get AI feature configuration", &e)))
}

pub async fn update_feature_config(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_ai_admin_write(ctx) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let module_id = a.get("module_id").cloned().unwrap_or(Value::Null);
        let before = fetch_feature_config(&client, &module_id).await?;
        let name = before.module_name();
        if (name == "spam" || name.starts_with("automation_")) && before.settings.is_empty() {
            return Err(plain_error(
                routing_guidance(&name)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!(
                            "Module '{name}' exposes no editable settings in area '{}'.",
                            before.area
                        )
                    }),
            ));
        }
        let changes = a
            .get("settings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let original = a.get("original_values").and_then(Value::as_object);
        let body = build_bulk_update(&before, &changes, original)?;
        rate_limit("ai-feature-settings", 1000).await;
        client
            .put("/admin/site_settings/bulk_update.json", body)
            .await?;
        let refreshed = fetch_feature_config(&client, &module_id).await?;
        let mut m = Map::new();
        m.insert("success".into(), json!(true));
        m.insert(
            "updated_settings".into(),
            Value::Array(changes.keys().map(|k| json!(k)).collect()),
        );
        m.extend(refreshed.to_map());
        if let Some(g) = routing_guidance(&name) {
            m.insert("routing_guidance".into(), json!(g));
        }
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| ai_admin_error("update AI feature configuration", &e)))
}
