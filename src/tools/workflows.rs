//! Discourse Workflows plugin tools (tools/builtin/workflows/*).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::groups::shape_ordered;
use crate::ctx::Ctx;
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

const BASE: &str = "/admin/plugins/discourse-workflows";

fn workflow_error(action: &str, e: &anyhow::Error) -> Out {
    if let Some(z) = e.downcast_ref::<super::tag_groups::ZodErr>() {
        return validation_issues(
            z.0.iter()
                .map(|(p, i)| {
                    (
                        p.join("."),
                        i["message"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect(),
        );
    }
    if let Some(h) = http_error(e) {
        if h.status == 404 {
            return json_error(
                format!(
                    "Failed to {action}: workflows plugin disabled, item not found, or the API key is not admin"
                ),
                None,
            );
        }
        if let Some(d) = coal(&[get(&h.body, "errors"), get(&h.body, "error")]).filter(truthy) {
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
        if h.status == 429 {
            return json_error(
                format!("Failed to {action}: rate limited; retry"),
                Some(json!({ "status": 429 })),
            );
        }
    }
    json_error(format!("Failed to {action}: {}", msg(e)), None)
}

fn admin(ctx: &Ctx) -> Option<Out> {
    require_admin(&ctx.site)
}

fn write(ctx: &Ctx) -> Option<Out> {
    require_admin(&ctx.site).or_else(|| require_write(&ctx.site, ctx.opts.allow_writes))
}

/// workflows/common.ts queryString(): skips undefined, arrays as key[].
fn query_string(m: &Map<String, Value>) -> String {
    let mut p = Params::new();
    for (k, v) in m {
        match v {
            Value::Null => {}
            Value::Array(items) => {
                for i in items {
                    p.append(&format!("{k}[]"), js_string(i));
                }
            }
            other => {
                p.set(k, js_string(other));
            }
        }
    }
    let q = p.encode();
    if q.is_empty() { q } else { format!("?{q}") }
}

fn id_text(a: &Args, k: &str) -> String {
    a.get(k).map(js_string).unwrap_or_default()
}

/// Spread-assign: existing keys keep their position, new keys append.
fn assign(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    match v {
        Some(v) => {
            m.insert(k.to_string(), v);
        }
        None => {
            // `undefined` keeps an existing key's slot but serializes away.
            m.shift_remove(k);
        }
    }
}

fn to_connection_list(v: &Value) -> anyhow::Result<Vec<Value>> {
    let mut out = Vec::new();
    let Some(obj) = v.as_object() else {
        return Ok(out);
    };
    for (from, ports) in obj {
        let Some(ports) = ports.as_object() else {
            continue;
        };
        for (ty, groups) in ports {
            let Some(groups) = groups.as_array() else {
                anyhow::bail!("groups.forEach is not a function")
            };
            for (oi, edges) in groups.iter().enumerate() {
                for edge in arr(Some(edges)) {
                    out.push(json!({
                        "from": from, "to": get(edge, "node").cloned().unwrap_or(Value::Null), "type": ty,
                        "output_index": oi, "input_index": coal_or(&[get(edge, "index")], json!(0)),
                    }));
                }
            }
        }
    }
    Ok(out)
}

fn flat_edge(raw: &Value, idx: usize) -> anyhow::Result<(String, String, String, u64, Value)> {
    let mut issues = Vec::new();
    let s = |k: &str, issues: &mut Vec<(Vec<String>, Value)>| -> String {
        match get(raw, k) {
            Some(Value::String(x)) if !x.is_empty() => x.clone(),
            Some(Value::String(_)) => {
                issues.push((
                    vec![idx.to_string(), k.into()],
                    json!({ "message": "Too small: expected string to have >=1 characters" }),
                ));
                String::new()
            }
            other => {
                let t = match other {
                    None => "undefined",
                    Some(Value::Null) => "null",
                    Some(Value::Number(_)) => "number",
                    Some(Value::Bool(_)) => "boolean",
                    Some(Value::Array(_)) => "array",
                    _ => "object",
                };
                issues.push((
                    vec![idx.to_string(), k.into()],
                    json!({ "message": format!("Invalid input: expected string, received {t}") }),
                ));
                String::new()
            }
        }
    };
    let from = s("from", &mut issues);
    let to = s("to", &mut issues);
    let ty = if get(raw, "type").is_none() {
        "main".to_string()
    } else {
        s("type", &mut issues)
    };
    let oi = get(raw, "output_index")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ii = get(raw, "input_index").cloned().unwrap_or(json!(0));
    if !issues.is_empty() {
        return Err(super::tag_groups::ZodErr(issues).into());
    }
    Ok((from, to, ty, oi, ii))
}

fn to_nested(v: &Value) -> anyhow::Result<Value> {
    let Value::Array(edges) = v else {
        return Ok(v.clone());
    };
    let mut nested = Map::new();
    for (i, raw) in edges.iter().enumerate() {
        let (from, to, ty, oi, ii) = flat_edge(raw, i)?;
        let ports = nested.entry(from).or_insert_with(|| json!({}));
        let groups = ports
            .as_object_mut()
            .unwrap()
            .entry(ty)
            .or_insert_with(|| json!([]));
        let g = groups.as_array_mut().unwrap();
        while g.len() as u64 <= oi {
            g.push(json!([]));
        }
        g[oi as usize]
            .as_array_mut()
            .unwrap()
            .push(json!({ "node": to, "type": "main", "index": ii }));
    }
    let mut out = Value::Object(nested);
    js_key_order(&mut out);
    Ok(out)
}

/// Parsed (zod) connections: flat edges get defaults and lose unknown keys.
fn parse_connections(v: &Value) -> Value {
    match v {
        Value::Array(edges) => Value::Array(
            edges
                .iter()
                .map(|e| {
                    json!({
                        "from": get(e, "from").cloned().unwrap_or(Value::Null),
                        "to": get(e, "to").cloned().unwrap_or(Value::Null),
                        "type": get(e, "type").cloned().unwrap_or(json!("main")),
                        "output_index": get(e, "output_index").cloned().unwrap_or(json!(0)),
                        "input_index": get(e, "input_index").cloned().unwrap_or(json!(0)),
                    })
                })
                .collect(),
        ),
        Value::Object(o) => {
            let mut out = Map::new();
            for (from, ports) in o {
                let mut pm = Map::new();
                for (ty, groups) in ports.as_object().into_iter().flatten() {
                    let gs: Vec<Value> = arr(Some(groups))
                        .iter()
                        .map(|g| {
                            Value::Array(
                                arr(Some(g))
                                    .iter()
                                    .map(|e| reorder(e, &["node", "type", "index"]))
                                    .collect(),
                            )
                        })
                        .collect();
                    pm.insert(ty.clone(), Value::Array(gs));
                }
                out.insert(from.clone(), Value::Object(pm));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// zod passthrough output order: shape keys first, then the rest.
fn reorder(v: &Value, shape: &[&str]) -> Value {
    let Some(o) = v.as_object() else {
        return v.clone();
    };
    let mut m = Map::new();
    for k in shape {
        if let Some(x) = o.get(*k) {
            m.insert(k.to_string(), x.clone());
        }
    }
    for (k, x) in o {
        if !shape.contains(&k.as_str()) {
            m.insert(k.clone(), x.clone());
        }
    }
    Value::Object(m)
}

const NODE_SHAPE: &[&str] = &[
    "id",
    "type",
    "name",
    "parameters",
    "credentials",
    "position",
];

fn parse_nodes(v: &Value) -> Value {
    Value::Array(
        arr(Some(v))
            .iter()
            .map(|n| reorder(n, NODE_SHAPE))
            .collect(),
    )
}

fn shape_workflow(raw: &Value) -> Value {
    let wf = coal_or(&[get(raw, "workflow")], raw.clone());
    let mut m = wf.as_object().cloned().unwrap_or_default();
    let shrink = |u: Option<&Value>| -> Option<Value> {
        match u {
            Some(x) if truthy(x) => {
                let mut s = Map::new();
                insert_some(&mut s, "id", get(x, "id").cloned());
                insert_some(&mut s, "username", get(x, "username").cloned());
                Some(Value::Object(s))
            }
            other => other.cloned(),
        }
    };
    let cb = shrink(get(&wf, "created_by"));
    let ub = shrink(get(&wf, "updated_by"));
    assign(&mut m, "created_by", cb);
    assign(&mut m, "updated_by", ub);
    let conns = coal_or(&[get(&wf, "connections")], json!({}));
    m.insert("connections".into(), conns.clone());
    m.insert(
        "connection_list".into(),
        Value::Array(to_connection_list(&conns).unwrap_or_default()),
    );
    Value::Object(m)
}

fn execution_result(raw: &Value) -> Value {
    let ex = coal_or(&[get(raw, "execution")], raw.clone());
    let mut e = Map::new();
    insert_some(&mut e, "id", get(&ex, "id").cloned());
    insert_some(&mut e, "workflow_id", get(&ex, "workflow_id").cloned());
    e.insert(
        "status".into(),
        coal_or(&[get(&ex, "status")], json!("pending")),
    );
    json!({ "execution": e, "poll": "discourse_get_workflow_execution" })
}

fn paginated(name: &str, items: Vec<Value>, meta: Vec<(&str, Option<Value>)>) -> Value {
    let mut m = Map::new();
    for (k, v) in meta {
        insert_some(&mut m, k, v);
    }
    let mut out = Map::new();
    out.insert(name.into(), Value::Array(items));
    out.insert("meta".into(), Value::Object(m));
    Value::Object(out)
}

macro_rules! wf_tool {
    ($name:ident, $action:expr, |$ctx:ident, $a:ident| $body:block) => {
        pub async fn $name($ctx: &Ctx, $a: &Args) -> R {
            let res: anyhow::Result<Out> = async $body.await;
            Ok(res.unwrap_or_else(|e| workflow_error($action, &e)))
        }
    };
}

wf_tool!(list_workflows, "list workflows", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let args = shape_ordered("discourse_list_workflows", a, &[]);
    let data = client
        .get(&format!("{BASE}/workflows.json{}", query_string(&args)))
        .await?;
    let rows: Vec<Value> = arr(get(&data, "workflows"))
        .iter()
        .map(|w| {
            let triggers: Vec<Value> = arr(get(w, "nodes"))
                .iter()
                .filter(|n| {
                    get(n, "type")
                        .map(|t| {
                            if t.is_null() {
                                String::new()
                            } else {
                                js_string(t)
                            }
                        })
                        .unwrap_or_default()
                        .starts_with("trigger:")
                })
                .map(|n| {
                    let mut t = Map::new();
                    for k in ["id", "name", "type"] {
                        insert_some(&mut t, k, get(n, k).cloned());
                    }
                    Value::Object(t)
                })
                .collect();
            let mut r = Map::new();
            for k in [
                "id",
                "name",
                "tags",
                "has_unpublished_changes",
                "last_execution_status",
                "last_execution_at",
                "timezone",
            ] {
                insert_some(&mut r, k, get(w, k).cloned());
            }
            r.insert("triggers".into(), Value::Array(triggers));
            Value::Object(r)
        })
        .collect();
    let meta = coal_or(&[get(&data, "meta")], json!({}));
    let lm = get(&meta, "load_more_workflows").cloned();
    Ok(json_response(paginated(
        "workflows",
        rows,
        vec![
            ("total", get(&meta, "total_rows_workflows").cloned()),
            ("limit", a.get("limit").cloned()),
            ("has_more", Some(json!(lm.as_ref().is_some_and(truthy)))),
            ("next_cursor", Some(coal_or(&[lm.as_ref()], Value::Null))),
        ],
    )))
});

wf_tool!(get_workflow, "get workflow", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    Ok(json_response(shape_workflow(
        &client
            .get(&format!("{BASE}/workflows/{}.json", id_text(a, "id")))
            .await?,
    )))
});

fn output_keys(node: &Value) -> Vec<Value> {
    let ports = get(node, "ports");
    let v = coal_or(
        &[
            get(node, "outputs"),
            ports.and_then(|p| get(p, "outputs")),
            ports,
        ],
        json!({}),
    );
    match &v {
        Value::Array(items) => items
            .iter()
            .map(|i| {
                if i.is_string() {
                    i.clone()
                } else {
                    coal_or(
                        &[get(i, "type"), get(i, "name"), get(i, "key")],
                        Value::Null,
                    )
                }
            })
            .filter(truthy)
            .collect(),
        Value::Object(o) => o.keys().map(|k| json!(k)).collect(),
        Value::String(s) => (0..s.encode_utf16().count())
            .map(|i| json!(i.to_string()))
            .collect(),
        _ => vec![],
    }
}

wf_tool!(list_node_types, "list workflow node types", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let data = client.get(&format!("{BASE}/node-types.json")).await?;
    let raw = coal_or(&[get(&data, "node_types")], json!([]));
    let mut nodes: Vec<Value> = match &raw {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o
            .iter()
            .map(|(id, n)| {
                let mut m = Map::new();
                m.insert("identifier".into(), json!(id));
                if let Some(no) = n.as_object() {
                    for (k, v) in no {
                        m.insert(k.clone(), v.clone());
                    }
                }
                Value::Object(m)
            })
            .collect(),
        _ => vec![],
    };
    let ident = a
        .str("identifier")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(kind) = a.str("kind").filter(|s| !s.is_empty()) {
        nodes.retain(|n| {
            get(n, "kind") == Some(&json!(kind))
                || coal_nn(&[get(n, "identifier")])
                    .map(|i| js_string(&i))
                    .unwrap_or_default()
                    .starts_with(&format!("{kind}:"))
        });
    }
    if a.flag("manually_triggerable_only") {
        nodes.retain(|n| get(n, "manually_triggerable").is_some_and(truthy));
    }
    if let Some(i) = &ident {
        nodes.retain(|n| get(n, "identifier") == Some(&json!(i)));
    }
    let node_types: Vec<Value> = nodes
        .iter()
        .map(|n| {
            let mut m = Map::new();
            let keys: &[&str] = if ident.is_some() {
                &[
                    "identifier",
                    "kind",
                    "available",
                    "manually_triggerable",
                    "label",
                    "properties",
                    "inputs",
                    "outputs",
                    "ports",
                    "output_contracts",
                    "capabilities",
                ]
            } else {
                &[
                    "identifier",
                    "kind",
                    "available",
                    "manually_triggerable",
                    "label",
                ]
            };
            for k in keys {
                insert_some(&mut m, k, get(n, k).cloned());
            }
            if ident.is_none() {
                m.insert("outputs".into(), Value::Array(output_keys(n)));
            }
            Value::Object(m)
        })
        .collect();
    let mut out = Map::new();
    out.insert("node_types".into(), Value::Array(node_types));
    if ident.is_some() {
        insert_some(
            &mut out,
            "credential_types",
            get(&data, "credential_types").cloned(),
        );
        insert_some(
            &mut out,
            "expression_context",
            get(&data, "expression_context").cloned(),
        );
    }
    Ok(json_response(Value::Object(out)))
});

wf_tool!(resolve_entity, "resolve workflow entity", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let kind = a.str("kind").unwrap_or_default().to_string();
    let query = a.str("query").unwrap_or_default().to_string();
    let endpoint = match kind.as_str() {
        "category" => "/categories.json".to_string(),
        "tag" => "/tags.json".into(),
        "user" => "/u/search/users.json".into(),
        "group" => "/groups.json".into(),
        "badge" => "/badges.json".into(),
        "data_table" => format!("{BASE}/data-tables.json"),
        _ => "/chat/api/channels.json".into(),
    };
    let (_, client) = ctx.site.ensure_selected()?;
    let suffix = if kind == "user" {
        format!("?term={}", encode_component(&query))
    } else {
        String::new()
    };
    let data = client.get(&format!("{endpoint}{suffix}")).await?;
    let cands = match kind.as_str() {
        "category" => coal(&[
            get(&data, "category_list").and_then(|c| get(c, "categories")),
            get(&data, "categories"),
        ]),
        "tag" => coal(&[get(&data, "tags")]),
        "user" => coal(&[get(&data, "users")]),
        "group" => coal(&[get(&data, "groups")]),
        "badge" => coal(&[get(&data, "badges")]),
        "chat_channel" => coal(&[get(&data, "channels"), get(&data, "chat_channels")]),
        _ => coal(&[get(&data, "data_tables"), get(&data, "tables")]),
    }
    .unwrap_or(json!([]));
    let needle = query.to_lowercase();
    let label = |i: &Value| {
        coal(&[
            get(i, "name"),
            get(i, "username"),
            get(i, "text"),
            get(i, "slug"),
        ])
    };
    let matches: Vec<Value> = arr(Some(&cands))
        .iter()
        .filter(|i| {
            label(i)
                .map(|v| js_string(&v))
                .unwrap_or_default()
                .to_lowercase()
                .contains(&needle)
        })
        .take(10)
        .map(|i| {
            let mut m = Map::new();
            insert_some(&mut m, "id", coal(&[get(i, "id"), get(i, "name")]));
            insert_some(&mut m, "name", label(i));
            insert_some(&mut m, "slug", get(i, "slug").cloned());
            insert_some(&mut m, "username", get(i, "username").cloned());
            Value::Object(m)
        })
        .collect();
    Ok(json_response(json!({ "kind": kind, "matches": matches })))
});

wf_tool!(list_templates, "list workflow templates", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let path = match a.str("id").filter(|s| !s.is_empty()) {
        Some(id) => format!("{BASE}/templates/{id}.json"),
        None => format!("{BASE}/templates.json"),
    };
    Ok(json_response(client.get(&path).await?))
});

wf_tool!(list_executions, "list workflow executions", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let route = match a.get("workflow_id") {
        None => format!("{BASE}/executions.json"),
        Some(w) => format!("{BASE}/workflows/{}/executions.json", js_string(w)),
    };
    let mut q = Map::new();
    insert_some(&mut q, "cursor", a.get("cursor").cloned());
    insert_some(&mut q, "limit", a.get("limit").cloned());
    let data = client.get(&format!("{route}{}", query_string(&q))).await?;
    let ex = coal_or(&[get(&data, "executions")], json!([]));
    let lm = get(&data, "meta")
        .and_then(|m| get(m, "load_more_executions"))
        .cloned();
    Ok(json_response(paginated(
        "executions",
        arr(Some(&ex)).to_vec(),
        vec![
            ("limit", a.get("limit").cloned()),
            ("has_more", Some(json!(lm.as_ref().is_some_and(truthy)))),
            ("next_cursor", Some(coal_or(&[lm.as_ref()], Value::Null))),
        ],
    )))
});

wf_tool!(get_execution, "get workflow execution", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    Ok(json_response(
        client
            .get(&format!("{BASE}/executions/{}.json", id_text(a, "id")))
            .await?,
    ))
});

wf_tool!(list_versions, "list workflow versions", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let data = client
        .get(&format!(
            "{BASE}/workflows/{}/versions.json",
            id_text(a, "workflow_id")
        ))
        .await?;
    let versions: Vec<Value> = arr(get(&data, "versions"))
        .iter()
        .map(|v| {
            let mut m = Map::new();
            insert_some(&mut m, "id", coal(&[get(v, "id"), get(v, "version_id")]));
            insert_some(
                &mut m,
                "version_id",
                coal(&[get(v, "version_id"), get(v, "id")]),
            );
            insert_some(&mut m, "created_at", get(v, "created_at").cloned());
            let cb = get(v, "created_by").map(|c| {
                if truthy(c) {
                    let mut s = Map::new();
                    insert_some(&mut s, "id", get(c, "id").cloned());
                    insert_some(&mut s, "username", get(c, "username").cloned());
                    Value::Object(s)
                } else {
                    c.clone()
                }
            });
            insert_some(&mut m, "created_by", cb);
            insert_some(&mut m, "published", get(v, "published").cloned());
            Value::Object(m)
        })
        .collect();
    Ok(json_response(json!({ "versions": versions })))
});

wf_tool!(list_credentials, "list workflow credentials", |ctx, a| {
    if let Some(e) = admin(ctx) {
        return Ok(e);
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let args = shape_ordered("discourse_list_workflow_credentials", a, &[]);
    let data = client
        .get(&format!("{BASE}/credentials.json{}", query_string(&args)))
        .await?;
    let mut creds = arr(coal(&[get(&data, "credentials")]).as_ref()).to_vec();
    if let Some(t) = a.str("type").filter(|s| !s.is_empty()) {
        creds.retain(|c| {
            get(c, "type") == Some(&json!(t)) || get(c, "credential_type") == Some(&json!(t))
        });
    }
    let lm = get(&data, "meta")
        .and_then(|m| get(m, "load_more_credentials"))
        .cloned();
    Ok(json_response(paginated(
        "credentials",
        creds,
        vec![
            ("limit", a.get("limit").cloned()),
            ("has_more", Some(json!(lm.as_ref().is_some_and(truthy)))),
            ("next_cursor", Some(coal_or(&[lm.as_ref()], Value::Null))),
        ],
    )))
});

wf_tool!(
    evaluate_expression,
    "evaluate workflow expression",
    |ctx, a| {
        if let Some(e) = admin(ctx) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let body = shape_ordered("discourse_evaluate_workflow_expression", a, &[]);
        Ok(json_response(
            client
                .post(
                    &format!("{BASE}/expressions/evaluate.json"),
                    Value::Object(body),
                )
                .await?,
        ))
    }
);

wf_tool!(create_workflow, "create workflow", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    if a.get("nodes").is_some() != a.get("connections").is_some() {
        anyhow::bail!("nodes and connections must be provided together");
    }
    let template_id = a
        .str("template_id")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if template_id.is_some() && a.get("nodes").is_some() {
        anyhow::bail!("template_id cannot be combined with nodes/connections");
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let mut nodes = a.get("nodes").map(parse_nodes);
    let mut conns = a.get("connections").map(parse_connections);
    if let Some(t) = &template_id {
        let raw = client.get(&format!("{BASE}/templates/{t}.json")).await?;
        let tpl = coal_or(&[get(&raw, "template")], raw.clone());
        nodes = Some(coal_or(&[get(&tpl, "nodes")], json!([])));
        conns = Some(coal_or(&[get(&tpl, "connections")], json!({})));
    }
    rate_limit("workflow", 1000).await;
    let mut wf = Map::new();
    wf.insert("name".into(), a.get("name").cloned().unwrap_or(Value::Null));
    if let (Some(n), Some(c)) = (&nodes, &conns) {
        if truthy(n) && truthy(c) {
            wf.insert("nodes".into(), n.clone());
            wf.insert("connections".into(), to_nested(c)?);
        }
    }
    insert_some(&mut wf, "tags", a.get("tags").cloned());
    insert_some(&mut wf, "static_data", a.get("static_data").cloned());
    Ok(json_response(shape_workflow(
        &client
            .post(&format!("{BASE}/workflows.json"), json!({ "workflow": wf }))
            .await?,
    )))
});

fn uuid_v4() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

fn resolve_node(nodes: &[Value], r: &str) -> anyhow::Result<usize> {
    let m: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| get(n, "id") == Some(&json!(r)) || get(n, "name") == Some(&json!(r)))
        .map(|(i, _)| i)
        .collect();
    if m.len() != 1 {
        anyhow::bail!("Could not uniquely resolve workflow node '{r}'");
    }
    Ok(m[0])
}

fn apply_operations(
    source_nodes: &Value,
    source_conns: &Value,
    ops: &[Value],
) -> anyhow::Result<(Value, Value)> {
    let mut nodes: Vec<Value> = arr(Some(source_nodes)).to_vec();
    let mut flat = to_connection_list(source_conns)?;
    let s = |o: &Value, k: &str| {
        get(o, k)
            .and_then(Value::as_str)
            .filter(|x| !x.is_empty())
            .map(str::to_string)
    };
    for op in ops {
        match get(op, "op").and_then(Value::as_str).unwrap_or_default() {
            "add_node" => {
                let mut node = reorder(get(op, "node").unwrap_or(&json!({})), NODE_SHAPE);
                let id =
                    coal_nn(&[get(op, "id"), get(&node, "id")]).unwrap_or_else(|| json!(uuid_v4()));
                node.as_object_mut()
                    .unwrap()
                    .insert("id".into(), id.clone());
                if nodes
                    .iter()
                    .any(|n| get(n, "id") == Some(&id) || get(n, "name") == get(&node, "name"))
                {
                    anyhow::bail!(
                        "Workflow node id or name already exists: '{}'",
                        get(&node, "name").map(js_string).unwrap_or_default()
                    );
                }
                nodes.push(node);
            }
            "update_node_parameters" => {
                let r = s(op, "id")
                    .or_else(|| get(op, "name").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                let i = resolve_node(&nodes, &r)?;
                let mut params = get(&nodes[i], "parameters")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for (k, v) in get(op, "parameters")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    params.insert(k.clone(), v.clone());
                }
                nodes[i]
                    .as_object_mut()
                    .unwrap()
                    .insert("parameters".into(), Value::Object(params));
            }
            "rename_node" => {
                let r = s(op, "id")
                    .or_else(|| {
                        get(op, "current_name")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                let i = resolve_node(&nodes, &r)?;
                let new = get(op, "name").cloned().unwrap_or(Value::Null);
                if nodes
                    .iter()
                    .enumerate()
                    .any(|(j, n)| j != i && get(n, "name") == Some(&new))
                {
                    anyhow::bail!("Workflow node name already exists: '{}'", js_string(&new));
                }
                let old = get(&nodes[i], "name").cloned().unwrap_or(Value::Null);
                nodes[i]
                    .as_object_mut()
                    .unwrap()
                    .insert("name".into(), new.clone());
                for e in flat.iter_mut() {
                    if e["from"] == old {
                        e["from"] = new.clone();
                    }
                    if e["to"] == old {
                        e["to"] = new.clone();
                    }
                }
            }
            "remove_node" => {
                let r = s(op, "id")
                    .or_else(|| get(op, "name").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                let i = resolve_node(&nodes, &r)?;
                let n = nodes.remove(i);
                let name = get(&n, "name").cloned().unwrap_or(Value::Null);
                flat.retain(|e| e["from"] != name && e["to"] != name);
            }
            "add_connection" => {
                let from = get(
                    &nodes[resolve_node(
                        &nodes,
                        get(op, "from").and_then(Value::as_str).unwrap_or_default(),
                    )?],
                    "name",
                )
                .cloned();
                let to = get(
                    &nodes[resolve_node(
                        &nodes,
                        get(op, "to").and_then(Value::as_str).unwrap_or_default(),
                    )?],
                    "name",
                )
                .cloned();
                let mut e = Map::new();
                insert_some(&mut e, "from", from);
                insert_some(&mut e, "to", to);
                e.insert("type".into(), coal_or(&[get(op, "type")], json!("main")));
                e.insert(
                    "output_index".into(),
                    coal_or(&[get(op, "output_index")], json!(0)),
                );
                e.insert(
                    "input_index".into(),
                    coal_or(&[get(op, "input_index")], json!(0)),
                );
                flat.push(Value::Object(e));
            }
            "remove_connection" => {
                let from = get(
                    &nodes[resolve_node(
                        &nodes,
                        get(op, "from").and_then(Value::as_str).unwrap_or_default(),
                    )?],
                    "name",
                )
                .cloned();
                let to = get(
                    &nodes[resolve_node(
                        &nodes,
                        get(op, "to").and_then(Value::as_str).unwrap_or_default(),
                    )?],
                    "name",
                )
                .cloned();
                flat.retain(|e| {
                    !(e.get("from") == from.as_ref()
                        && e.get("to") == to.as_ref()
                        && get(op, "type").is_none_or(|t| e.get("type") == Some(t))
                        && get(op, "output_index").is_none_or(|t| {
                            e.get("output_index").and_then(Value::as_f64) == t.as_f64()
                        })
                        && get(op, "input_index").is_none_or(|t| {
                            e.get("input_index").and_then(Value::as_f64) == t.as_f64()
                        }))
                });
            }
            _ => {}
        }
    }
    Ok((Value::Array(nodes), to_nested(&Value::Array(flat))?))
}

/// zod output for one operation: first matching union branch, unknown keys stripped.
fn parse_operation(op: &Value) -> Value {
    let keys: &[&str] = match get(op, "op").and_then(Value::as_str).unwrap_or_default() {
        "add_node" => &["op", "id", "node"],
        "update_node_parameters" => &["op", "parameters", "id", "name"],
        "rename_node" => &["op", "name", "id", "current_name"],
        "remove_node" => &["op", "id", "name"],
        _ => &["op", "from", "to", "type", "output_index", "input_index"],
    };
    let mut m = Map::new();
    for k in keys {
        if let Some(v) = get(op, k) {
            m.insert(k.to_string(), v.clone());
        }
    }
    Value::Object(m)
}

wf_tool!(update_workflow, "update workflow", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    if a.get("nodes").is_some() != a.get("connections").is_some() {
        anyhow::bail!("nodes and connections must be provided together");
    }
    if a.get("operations").is_some() && a.get("nodes").is_some() {
        anyhow::bail!("operations cannot be combined with nodes/connections");
    }
    if !a.0.iter().any(|(k, _)| k != "id") {
        anyhow::bail!("No workflow fields to update");
    }
    let (_, client) = ctx.site.ensure_selected()?;
    let id = id_text(a, "id");
    let mut nodes = a.get("nodes").map(parse_nodes);
    let mut conns = match a.get("connections") {
        Some(c) => Some(to_nested(&parse_connections(c))?),
        None => None,
    };
    if a.get("nodes").is_some() || a.get("operations").is_some() {
        let raw = client.get(&format!("{BASE}/workflows/{id}.json")).await?;
        let cur = coal_or(&[get(&raw, "workflow")], raw.clone());
        if let Some(ops) = a.array("operations") {
            let ops: Vec<Value> = ops.iter().map(parse_operation).collect();
            let (n, c) = apply_operations(
                &coal_or(&[get(&cur, "nodes")], json!([])),
                &coal_or(&[get(&cur, "connections")], json!({})),
                &ops,
            )?;
            nodes = Some(n);
            conns = Some(c);
        }
    }
    let mut meta = Map::new();
    for k in [
        "name",
        "tags",
        "timezone",
        "error_workflow_id",
        "static_data",
        "autosaved",
    ] {
        insert_some(&mut meta, k, a.raw(k).cloned());
    }
    if let (Some(n), Some(c)) = (nodes, conns) {
        meta.insert("nodes".into(), n);
        meta.insert("connections".into(), c);
    }
    let mut response: Option<Value> = None;
    if !meta.is_empty() {
        rate_limit("workflow", 1000).await;
        response = Some(
            client
                .put(
                    &format!("{BASE}/workflows/{id}.json"),
                    json!({ "workflow": meta }),
                )
                .await?,
        );
    }
    if let Some(p) = a.get("published") {
        rate_limit("workflow", 1000).await;
        let mut publish = Map::new();
        publish.insert("published".into(), p.clone());
        insert_some(&mut publish, "name", a.get("name").cloned());
        response = Some(
            client
                .put(
                    &format!("{BASE}/workflows/{id}.json"),
                    json!({ "workflow": publish }),
                )
                .await?,
        );
    }
    let resp = response
        .filter(|r| !r.is_null())
        .unwrap_or_else(|| json!({ "id": a.get("id").cloned().unwrap_or(Value::Null) }));
    Ok(json_response(shape_workflow(&resp)))
});

wf_tool!(delete_workflow, "delete workflow", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    client
        .delete(&format!("{BASE}/workflows/{}.json", id_text(a, "id")), None)
        .await?;
    Ok(json_response(
        json!({ "deleted": true, "id": a.get("id").cloned().unwrap_or(Value::Null) }),
    ))
});

wf_tool!(discard_draft, "discard workflow draft", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    Ok(json_response(
        client
            .post(
                &format!("{BASE}/workflows/{}/discard-draft.json", id_text(a, "id")),
                json!({}),
            )
            .await?,
    ))
});

wf_tool!(restore_version, "restore workflow version", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    let path = format!(
        "{BASE}/workflows/{}/versions/{}/restore.json",
        id_text(a, "workflow_id"),
        id_text(a, "version_id")
    );
    Ok(json_response(client.post(&path, json!({})).await?))
});

wf_tool!(run_workflow, "run workflow", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    let body = shape_ordered("discourse_run_workflow", a, &[]);
    Ok(json_response(execution_result(
        &client
            .post(&format!("{BASE}/executions.json"), Value::Object(body))
            .await?,
    )))
});

wf_tool!(run_workflow_step, "run workflow step", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    let body = shape_ordered("discourse_run_workflow_step", a, &[]);
    Ok(json_response(execution_result(
        &client
            .post(&format!("{BASE}/step-executions.json"), Value::Object(body))
            .await?,
    )))
});

wf_tool!(update_pin_data, "update workflow pin data", |ctx, a| {
    if let Some(e) = write(ctx) {
        return Ok(e);
    }
    rate_limit("workflow", 1000).await;
    let (_, client) = ctx.site.ensure_selected()?;
    let mut body = Map::new();
    body.insert(
        "node_name".into(),
        a.get("node_name").cloned().unwrap_or(Value::Null),
    );
    let items = a.get("items").map(|its| {
        Value::Array(
            arr(Some(its))
                .iter()
                .map(|i| json!({ "json": i.get("json").cloned().unwrap_or(json!({})) }))
                .collect(),
        )
    });
    let pinned = items.is_some();
    insert_some(&mut body, "items", items);
    client
        .put(
            &format!(
                "{BASE}/workflows/{}/pin-data.json",
                id_text(a, "workflow_id")
            ),
            Value::Object(body),
        )
        .await?;
    Ok(json_response(
        json!({ "ok": true, "node_name": a.get("node_name").cloned().unwrap_or(Value::Null), "pinned": pinned }),
    ))
});

/// Union refinements on operations[] that JSON Schema cannot express.
pub fn refine_operations(a: &Args) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, op) in a.array("operations").into_iter().flatten().enumerate() {
        let has = |k: &str| {
            get(op, k)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        };
        match get(op, "op").and_then(Value::as_str).unwrap_or_default() {
            "update_node_parameters" | "remove_node" if !has("id") && !has("name") => {
                out.push((format!("operations[{i}]"), "Provide id or name".into()))
            }
            "rename_node" if !has("id") && !has("current_name") => out.push((
                format!("operations[{i}]"),
                "Provide id or current_name".into(),
            )),
            _ => {}
        }
    }
    out
}
