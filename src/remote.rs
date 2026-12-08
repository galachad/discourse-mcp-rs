//! Remote tool discovery through the Discourse Tool Execution API (`/ai/tools`).

use serde_json::{Map, Value, json};

use crate::ctx::{Ctx, RemoteTool};
use crate::js::*;
use crate::resp::{Out, text_error};

fn make_safe_name(raw: Option<&str>, used: &mut Vec<String>) -> String {
    let base = raw.unwrap_or("tool").trim();
    let re = regex::Regex::new(r"[^a-zA-Z0-9_-]").unwrap();
    let mut safe = re.replace_all(base, "_").to_string();
    if !safe.starts_with("remote_") {
        safe = format!("remote_{safe}");
    }
    let re2 = regex::Regex::new(r"_+").unwrap();
    safe = re2.replace_all(&safe, "_").to_string();
    if safe.len() > 128 {
        safe.truncate(128);
    }
    if safe.is_empty() {
        safe = "remote_tool".into();
    }
    let mut candidate = safe.clone();
    let mut suffix = 2;
    while used.contains(&candidate) {
        let extra = format!("_{suffix}");
        let keep = 128usize.saturating_sub(extra.len()).max(1).min(safe.len());
        candidate = format!("{}{extra}", &safe[..keep]);
        suffix += 1;
    }
    used.push(candidate.clone());
    candidate
}

/// Convert the upstream JSON schema into the shallow object schema the
/// original exposes (types, descriptions and required fields).
pub fn normalize_schema(schema: &Value) -> Value {
    fn prop(v: &Value) -> Value {
        let mut m = Map::new();
        match v.get("type").and_then(Value::as_str) {
            Some(t @ ("string" | "number" | "integer" | "boolean")) => {
                m.insert("type".into(), json!(t));
            }
            Some("object") if v.get("properties").is_some() => return object(v),
            Some("array") if v.get("items").is_some() => {
                m.insert("type".into(), json!("array"));
                let inner = v.get("items").unwrap();
                let it = match inner.get("type").and_then(Value::as_str) {
                    Some("object") if inner.get("properties").is_some() => object(inner),
                    Some(t @ ("string" | "number" | "integer" | "boolean")) => json!({ "type": t }),
                    _ => json!({}),
                };
                m.insert("items".into(), it);
            }
            _ => {}
        }
        if let Some(d) = v.get("description") {
            m.insert("description".into(), d.clone());
        }
        Value::Object(m)
    }
    fn object(s: &Value) -> Value {
        let mut props = Map::new();
        if let Some(p) = s.get("properties").and_then(Value::as_object) {
            for (k, v) in p {
                props.insert(k.clone(), prop(v));
            }
        }
        let mut out = Map::new();
        out.insert("type".into(), json!("object"));
        out.insert("properties".into(), Value::Object(props));
        let req: Vec<Value> = arr(s.get("required"))
            .iter()
            .filter(|r| {
                r.as_str()
                    .map(|k| s["properties"].get(k).is_some())
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if !req.is_empty() {
            out.insert("required".into(), Value::Array(req));
        }
        Value::Object(out)
    }
    if schema.get("type").and_then(Value::as_str) == Some("object")
        && schema.get("properties").is_some()
    {
        object(schema)
    } else {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }
}

/// Discover remote tools for the selected site and store them on the context.
pub async fn try_register(ctx: &Ctx) {
    let res: anyhow::Result<usize> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let tools = client.get_quiet_404("/ai/tools").await?;
        let list: Vec<Value> = match &tools {
            Value::Array(a) => a.clone(),
            other => arr(get(other, "tools")).to_vec(),
        };
        if list.is_empty() {
            return Ok(0);
        }
        let mut used = Vec::new();
        let mut out = Vec::new();
        for t in &list {
            let name = t.get("name").and_then(Value::as_str);
            let safe = make_safe_name(name, &mut used);
            out.push(RemoteTool {
                safe_name: safe,
                name: name
                    .map(str::to_string)
                    .unwrap_or_else(|| js_string(&nul(t.get("name")))),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                input_schema: normalize_schema(t.get("inputSchema").unwrap_or(&Value::Null)),
            });
        }
        let n = out.len();
        {
            let mut cur = ctx.remote_tools.lock().unwrap();
            // Later registrations of an existing name are ignored (the SDK rejects duplicates).
            for t in out {
                if !cur.iter().any(|c| c.safe_name == t.safe_name) {
                    cur.push(t);
                }
            }
        }
        ctx.tools_changed.send_modify(|v| *v += 1);
        Ok(n)
    }
    .await;
    match res {
        Ok(0) => {}
        Ok(n) => ctx.logger.info(&format!(
            "Registered {n} remote tool(s) from Tool Execution API."
        )),
        Err(e) => ctx
            .logger
            .debug(&format!("No Tool Execution API detected: {e}")),
    }
}

/// Invoke a remote tool.
pub async fn call(ctx: &Ctx, tool: &RemoteTool, args: Value) -> Out {
    let res: anyhow::Result<String> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let res = client
            .post(
                &format!("/ai/tools/{}/call", encode_component(&tool.name)),
                json!({ "arguments": args, "context": {} }),
            )
            .await?;
        let result = coalesce([def(&res, "result"), Some(&res)]);
        let mut lines = vec![if truthy(&result) {
            js_string(&result)
        } else {
            String::new()
        }];
        let links: Vec<(String, Option<String>)> =
            arr(res.get("details").and_then(|d| d.get("artifacts")))
                .iter()
                .filter_map(|x| {
                    x.get("url").and_then(Value::as_str).map(|u| {
                        (
                            u.to_string(),
                            x.get("name").and_then(Value::as_str).map(str::to_string),
                        )
                    })
                })
                .collect();
        if !links.is_empty() {
            lines.push("\nArtifacts:".into());
            for (url, name) in links {
                lines.push(format!(
                    "- [{}]({url})",
                    name.filter(|n| !n.is_empty())
                        .unwrap_or_else(|| url.clone())
                ));
            }
        }
        Ok(lines.join("\n"))
    }
    .await;
    match res {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
        Err(e) => text_error(format!("Remote tool {} failed: {e}", tool.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        let mut used = Vec::new();
        assert_eq!(
            make_safe_name(Some("my tool.v2"), &mut used),
            "remote_my_tool_v2"
        );
        assert_eq!(
            make_safe_name(Some("my tool.v2"), &mut used),
            "remote_my_tool_v2_2"
        );
        assert_eq!(make_safe_name(Some("remote_x"), &mut used), "remote_x");
        assert_eq!(make_safe_name(None, &mut used), "remote_tool");
    }

    #[test]
    fn schema_normalization() {
        let s = normalize_schema(
            &json!({"type":"object","properties":{"q":{"type":"string","description":"d","minLength":3},"n":{"type":"integer"}},"required":["q"]}),
        );
        assert_eq!(
            s,
            json!({"type":"object","properties":{"q":{"type":"string","description":"d"},"n":{"type":"integer"}},"required":["q"]})
        );
    }
}
