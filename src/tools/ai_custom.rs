//! Discourse AI custom scripted tools (tools/builtin/ai_custom_tools/*).

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::ai::{
    AI_TOOLS_BASE, ai_admin_error, delete_success, require_ai_admin, require_ai_admin_write,
    strip_secret_bindings,
};
use super::args::Args;
use super::groups::shape_ordered;
use crate::ctx::Ctx;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

struct Guide {
    sections: Map<String, Value>,
    known: HashSet<String>,
    revision: String,
    uri: String,
    runtime: String,
}

static GUIDE: LazyLock<Guide> = LazyLock::new(|| {
    let v: Value = serde_json::from_str(include_str!("../../assets/ai_tool_guide.json"))
        .expect("valid guide data");
    Guide {
        sections: v["sections"].as_object().cloned().unwrap_or_default(),
        known: arr(v.get("known_bridge_methods"))
            .iter()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect(),
        revision: js_string(&v["revision"]),
        uri: js_string(&v["uri"]),
        runtime: js_string(&v["runtime"]),
    }
});

fn type_err(index: &Value, prop: &str) -> Option<anyhow::Error> {
    index
        .is_null()
        .then(|| anyhow::anyhow!("Cannot read properties of null (reading '{prop}')"))
}

async fn fetch_index(ctx: &Ctx) -> anyhow::Result<Value> {
    let (_, client) = ctx.site.ensure_selected()?;
    client.get(&format!("{AI_TOOLS_BASE}.json")).await
}

fn presets_of(index: &Value) -> Vec<Value> {
    arr(get(index, "meta").and_then(|m| get(m, "presets"))).to_vec()
}

fn find_live_preset(index: &Value, preset_id: &str) -> anyhow::Result<Value> {
    if let Some(e) = type_err(index, "meta") {
        return Err(e);
    }
    let preset = presets_of(index)
        .into_iter()
        .find(|p| get(p, "preset_id").and_then(Value::as_str) == Some(preset_id))
        .ok_or_else(|| anyhow::anyhow!("Unknown live preset '{preset_id}'"))?;
    match get(&preset, "script") {
        Some(Value::String(s)) if !s.is_empty() => Ok(preset),
        _ => Err(anyhow::anyhow!(
            "Preset '{preset_id}' is a category or has no script example"
        )),
    }
}

/// `loadLiveAuthoringGuide(...).text`, used by the authoring-guide resource.
pub async fn load_live_guide(ctx: &Ctx) -> anyhow::Result<String> {
    let index = fetch_index(ctx).await?;
    let preset = find_live_preset(&index, "empty_tool")?;
    Ok(js_string(&preset["script"]))
}

fn concise_text(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) if utf16_len(s) > 180 => json!(format!("{}…", utf16_slice(s, 179))),
        Some(Value::String(s)) => json!(s),
        other => nul(other),
    }
}

fn slim_parameters(v: Option<&Value>) -> Vec<Value> {
    arr(v)
        .iter()
        .map(|p| {
            let mut m = Map::new();
            insert_some(&mut m, "name", get(p, "name").cloned());
            insert_some(&mut m, "type", get(p, "type").cloned());
            m.insert(
                "required".into(),
                json!(get(p, "required") == Some(&json!(true))),
            );
            Value::Object(m)
        })
        .collect()
}

fn secret_aliases(v: Option<&Value>) -> Value {
    Value::Array(
        arr(v)
            .iter()
            .filter_map(|c| get(c, "alias").filter(|a| truthy(a)).cloned())
            .collect(),
    )
}

fn has_script(v: &Value) -> bool {
    matches!(get(v, "script"), Some(Value::String(s)) if !s.is_empty())
}

fn slim_preset(p: &Value) -> Value {
    let params = slim_parameters(get(p, "parameters"));
    let mut m = Map::new();
    for k in ["preset_id", "preset_name", "name", "tool_name"] {
        insert_some(&mut m, k, get(p, k).cloned());
    }
    m.insert("summary".into(), concise_text(get(p, "summary")));
    insert_some(&mut m, "category", get(p, "category").cloned());
    m.insert("parameter_count".into(), json!(params.len()));
    m.insert("parameters".into(), Value::Array(params));
    m.insert(
        "secret_aliases".into(),
        secret_aliases(get(p, "secret_contracts")),
    );
    m.insert("has_script".into(), json!(has_script(p)));
    Value::Object(m)
}

static BLOCK_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
static LINE_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("//[^\n\r\u{2028}\u{2029}]*").unwrap());
static BRIDGE_CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(http|llm|index|upload|chain|secrets|discourse|crypto)\.([A-Za-z_$][A-Za-z0-9_$]*)\s*\(").unwrap()
});
static SLEEP_CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsleep\s*\(").unwrap());

fn script_capabilities(script: &str) -> Vec<String> {
    let a = BLOCK_COMMENT.replace_all(script, " ");
    let b = LINE_COMMENT.replace_all(&a, " ");
    let mut calls: Vec<String> = BRIDGE_CALL
        .captures_iter(&b)
        .map(|c| format!("{}.{}", &c[1], &c[2]))
        .collect();
    if SLEEP_CALL.is_match(&b) {
        calls.push("global.sleep".into());
    }
    calls
}

fn stale_warnings(presets: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for p in presets {
        let Some(id) = get(p, "preset_id").filter(|v| truthy(v)) else {
            continue;
        };
        let Some(Value::String(script)) = get(p, "script") else {
            continue;
        };
        let mut seen = HashSet::new();
        for cap in script_capabilities(script) {
            if !seen.insert(cap.clone()) {
                continue;
            }
            if !GUIDE.known.contains(&cap) {
                out.push(json!({
                    "kind": "unknown_runtime_capability",
                    "preset_id": id,
                    "capability": cap,
                    "message": "The selected Discourse server exposes a runtime capability absent from the bundled focused guide."
                }));
            }
        }
    }
    out
}

async fn build_guide_response(
    ctx: &Ctx,
    topic: &str,
    preset_id: Option<&str>,
) -> anyhow::Result<Value> {
    let g = &*GUIDE;
    let mut m = Map::new();
    m.insert("topic".into(), json!(topic));
    m.insert("runtime".into(), json!(g.runtime));
    m.insert("reference_revision".into(), json!(g.revision));
    if topic == "preamble" {
        let index = fetch_index(ctx).await?;
        let preset = find_live_preset(&index, "empty_tool")?;
        m.insert("text".into(), preset["script"].clone());
        m.insert(
            "source".into(),
            json!({
                "kind": "live_server", "resource_uri": g.uri, "preset_id": "empty_tool",
                "discourse_paths": ["plugins/discourse-ai/lib/ai_tool_scripts/preamble.js", "plugins/discourse-ai/lib/ai_tool_scripts/presets/empty_tool.js"]
            }),
        );
        return Ok(Value::Object(m));
    }
    if topic == "presets" {
        let index = fetch_index(ctx).await?;
        if let Some(e) = type_err(&index, "meta") {
            return Err(e);
        }
        let presets = presets_of(&index);
        let warnings = stale_warnings(&presets);
        let selected = match preset_id.filter(|p| !p.is_empty()) {
            Some(p) => Some(find_live_preset(&index, p)?),
            None => None,
        };
        m.insert(
            "summary".into(),
            json!(match &selected {
                Some(_) => format!("Live preset {}", preset_id.unwrap_or_default()),
                None => "Live preset catalog; request one preset_id for its full script".into(),
            }),
        );
        m.insert("apis".into(), json!([]));
        m.insert("constraints".into(), json!([]));
        m.insert("security_warnings".into(), json!([]));
        m.insert(
            "examples".into(),
            json!(
                selected
                    .as_ref()
                    .map(|s| vec![s["script"].clone()])
                    .unwrap_or_default()
            ),
        );
        match &selected {
            Some(s) => {
                m.insert("preset".into(), s.clone());
            }
            None => {
                m.insert(
                    "presets".into(),
                    Value::Array(presets.iter().map(slim_preset).collect()),
                );
            }
        }
        let mut source = Map::new();
        source.insert("kind".into(), json!("live_server"));
        source.insert("resource_uri".into(), json!(g.uri));
        insert_some(&mut source, "preset_id", preset_id.map(|p| json!(p)));
        source.insert(
            "discourse_paths".into(),
            json!([
                "plugins/discourse-ai/app/models/ai_tool.rb",
                "plugins/discourse-ai/lib/ai_tool_scripts/presets/"
            ]),
        );
        m.insert("source".into(), Value::Object(source));
        if !warnings.is_empty() {
            m.insert("reference_may_be_stale".into(), json!(true));
            m.insert("stale_references".into(), Value::Array(warnings));
        }
        return Ok(Value::Object(m));
    }
    if let Some(Value::Object(sec)) = g.sections.get(topic) {
        for (k, v) in sec {
            m.insert(k.clone(), v.clone());
        }
    }
    m.insert(
        "source".into(),
        json!({
            "kind": "bundled_mcp_reference", "resource_uri": g.uri,
            "discourse_paths": ["plugins/discourse-ai/lib/ai_tool_scripts/preamble.js", "plugins/discourse-ai/lib/agents/tool_runner.rb", "plugins/discourse-ai/lib/agents/tool_runner/"]
        }),
    );
    Ok(Value::Object(m))
}

fn slim_index(index: &Value) -> anyhow::Result<Value> {
    if let Some(e) = type_err(index, "ai_tools") {
        return Err(e);
    }
    let tools: Vec<Value> = arr(get(index, "ai_tools"))
        .iter()
        .map(|t| {
            let params = slim_parameters(get(t, "parameters"));
            let mut m = Map::new();
            for k in ["id", "name", "tool_name"] {
                insert_some(&mut m, k, get(t, k).cloned());
            }
            m.insert("description".into(), concise_text(get(t, "description")));
            m.insert("summary".into(), concise_text(get(t, "summary")));
            m.insert("parameter_count".into(), json!(params.len()));
            m.insert("parameters".into(), Value::Array(params));
            m.insert(
                "secret_aliases".into(),
                secret_aliases(get(t, "secret_contracts")),
            );
            m.insert(
                "secret_bindings_configured".into(),
                json!(
                    get(t, "secret_bindings")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                ),
            );
            m.insert(
                "rag_upload_count".into(),
                json!(arr(get(t, "rag_uploads")).len()),
            );
            m.insert("has_script".into(), json!(has_script(t)));
            insert_some(&mut m, "updated_at", get(t, "updated_at").cloned());
            Value::Object(m)
        })
        .collect();
    let meta = coal_or(&[get(index, "meta")], json!({}));
    let id_name = |items: Option<&Value>| -> Vec<Value> {
        arr(items)
            .iter()
            .map(|i| {
                let mut m = Map::new();
                insert_some(&mut m, "id", get(i, "id").cloned());
                insert_some(&mut m, "name", get(i, "name").cloned());
                Value::Object(m)
            })
            .collect()
    };
    let total = tools.len();
    Ok(json!({
        "ai_tools": tools,
        "meta": {
            "presets": arr(get(&meta, "presets")).iter().map(slim_preset).collect::<Vec<_>>(),
            "llms": id_name(get(&meta, "llms")),
            "ai_secrets": id_name(get(&meta, "ai_secrets")),
            "settings": coal_or(&[get(&meta, "settings")], json!({})),
        },
        "total": total,
        "detail_tool": "discourse_ai_get_custom_tool",
        "preset_detail": "discourse_ai_get_custom_tool_guide with topic=presets and preset_id",
    }))
}

fn id_str(a: &Args) -> String {
    a.get("id").map(js_string).unwrap_or_default()
}

macro_rules! guarded {
    ($ctx:expr, $write:expr, $action:expr, $body:block) => {{
        let access = if $write {
            require_ai_admin_write($ctx)
        } else {
            require_ai_admin($ctx)
        };
        if let Some(e) = access {
            return Ok(e);
        }
        let res: anyhow::Result<Out> = async { $body }.await;
        Ok(res.unwrap_or_else(|e| ai_admin_error($action, &e)))
    }};
}

pub async fn get_guide(ctx: &Ctx, a: &Args) -> R {
    let topic = a.str("topic").unwrap_or("overview").to_string();
    let preset = a.string("preset_id");
    guarded!(ctx, false, "get custom-tool guide", {
        Ok(json_response(
            build_guide_response(
                ctx,
                &topic,
                if topic == "presets" {
                    preset.as_deref()
                } else {
                    None
                },
            )
            .await?,
        ))
    })
}

pub async fn list_custom_tools(ctx: &Ctx, _a: &Args) -> R {
    guarded!(ctx, false, "list custom tools", {
        Ok(json_response(slim_index(&fetch_index(ctx).await?)?))
    })
}

pub async fn get_custom_tool(ctx: &Ctx, a: &Args) -> R {
    guarded!(ctx, false, "get custom tool", {
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .get(&format!("{AI_TOOLS_BASE}/{}/edit.json", id_str(a)))
                .await?,
        ))
    })
}

pub async fn create_custom_tool(ctx: &Ctx, a: &Args) -> R {
    let payload = shape_ordered("discourse_ai_create_custom_tool", a, &[]);
    guarded!(ctx, true, "create custom tool", {
        rate_limit("ai-tool-create", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post(
                    &format!("{AI_TOOLS_BASE}.json"),
                    json!({ "ai_tool": payload }),
                )
                .await?,
        ))
    })
}

pub async fn update_custom_tool(ctx: &Ctx, a: &Args) -> R {
    let id = id_str(a);
    let mut payload = shape_ordered("discourse_ai_update_custom_tool", a, &["id"]);
    guarded!(ctx, true, "update custom tool", {
        if payload.is_empty() {
            return Ok(json_error(
                "Provide at least one custom-tool field to update",
                None,
            ));
        }
        let (_, client) = ctx.site.ensure_selected()?;
        if !payload.contains_key("rag_uploads") {
            let current = client
                .get(&format!("{AI_TOOLS_BASE}/{id}/edit.json"))
                .await?;
            let ups = get(&current, "ai_tool")
                .filter(|t| truthy(t))
                .and_then(|t| get(t, "rag_uploads"))
                .and_then(Value::as_array);
            let Some(ups) = ups else {
                return Ok(json_error(
                    "Could not read current custom-tool RAG uploads; refusing to update because Discourse would clear them",
                    None,
                ));
            };
            let ids: Vec<Value> = ups
                .iter()
                .map(|u| get(u, "id").cloned().unwrap_or(Value::Null))
                .collect();
            if ids
                .iter()
                .any(|i| !is_integer(Some(i)) || i.as_f64().unwrap_or(0.0) <= 0.0)
            {
                return Ok(json_error(
                    "Current custom tool returned invalid RAG upload IDs; refusing to update",
                    None,
                ));
            }
            payload.insert(
                "rag_uploads".into(),
                Value::Array(ids.into_iter().map(|i| json!({ "id": i })).collect()),
            );
        }
        rate_limit("ai-tool-update", 1000).await;
        Ok(json_response(
            client
                .put(
                    &format!("{AI_TOOLS_BASE}/{id}.json"),
                    json!({ "ai_tool": payload }),
                )
                .await?,
        ))
    })
}

pub async fn delete_custom_tool(ctx: &Ctx, a: &Args) -> R {
    guarded!(ctx, true, "delete custom tool", {
        rate_limit("ai-tool-delete", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        client
            .delete(&format!("{AI_TOOLS_BASE}/{}.json", id_str(a)), None)
            .await?;
        Ok(json_response(delete_success(
            "custom_tool",
            a.get("id").unwrap_or(&Value::Null),
        )))
    })
}

pub async fn test_custom_tool(ctx: &Ctx, a: &Args) -> R {
    guarded!(ctx, true, "test custom tool", {
        let mut tool = Map::new();
        insert_some(&mut tool, "script", a.get("script").cloned());
        insert_some(
            &mut tool,
            "secret_bindings",
            a.get("secret_bindings").cloned(),
        );
        let mut body = Map::new();
        body.insert(
            "parameters".into(),
            a.get("parameters").cloned().unwrap_or(json!({})),
        );
        if !tool.is_empty() {
            body.insert("ai_tool".into(), Value::Object(tool));
        }
        rate_limit("ai-tool-test", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post(
                    &format!("{AI_TOOLS_BASE}/{}/test.json", id_str(a)),
                    Value::Object(body),
                )
                .await?,
        ))
    })
}

pub async fn export_custom_tool(ctx: &Ctx, a: &Args) -> R {
    guarded!(ctx, false, "export custom tool", {
        let (_, client) = ctx.site.ensure_selected()?;
        let raw = client
            .get(&format!("{AI_TOOLS_BASE}/{}/export.json", id_str(a)))
            .await?;
        Ok(json_response(strip_secret_bindings(&raw)))
    })
}

pub async fn import_custom_tool(ctx: &Ctx, a: &Args) -> R {
    let force = a.flag("force");
    guarded!(ctx, true, "import custom tool", {
        if force && !a.flag("confirm_force") {
            return Ok(json_error(
                "force=true requires confirm_force=true because it overwrites an existing custom tool",
                None,
            ));
        }
        let raw = a.get("ai_tool").cloned().unwrap_or(json!({}));
        let props = crate::catalog::entry("discourse_ai_import_custom_tool")
            .and_then(|e| e.input_schema().pointer("/properties/ai_tool/properties"))
            .and_then(Value::as_object);
        let mut tool = Map::new();
        if let Some(props) = props {
            for k in props.keys() {
                if matches!(
                    k.as_str(),
                    "id" | "created_by_id" | "created_at" | "updated_at"
                ) {
                    continue;
                }
                insert_some(&mut tool, k, get(&raw, k).cloned());
            }
        }
        rate_limit("ai-tool-import", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        Ok(json_response(
            client
                .post(
                    &format!("{AI_TOOLS_BASE}/import.json"),
                    json!({ "ai_tool": tool, "force": force }),
                )
                .await?,
        ))
    })
}
