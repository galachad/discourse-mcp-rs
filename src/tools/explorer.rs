//! Data Explorer tools (tools/builtin/data_explorer/*).

use serde_json::{Map, Value, json};

use super::args::Args;
use crate::ctx::Ctx;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

pub fn transform_query(raw: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    insert_some(&mut m, "id", get(raw, "id").cloned());
    m.insert("name".into(), or_else(get(raw, "name"), json!("")));
    m.insert(
        "description".into(),
        or_else(get(raw, "description"), Value::Null),
    );
    m.insert(
        "username".into(),
        or([
            get(raw, "username"),
            path(raw, &["user", "username"]),
            Some(&Value::Null),
        ]),
    );
    m.insert(
        "group_ids".into(),
        if is_array(get(raw, "group_ids")) {
            get(raw, "group_ids").cloned().unwrap()
        } else {
            json!([])
        },
    );
    m.insert(
        "last_run_at".into(),
        or_else(get(raw, "last_run_at"), Value::Null),
    );
    m
}

pub fn transform_query_detail(raw: &Value) -> Value {
    let mut m = transform_query(raw);
    m.insert("sql".into(), or_else(get(raw, "sql"), json!("")));
    let params: Vec<Value> = arr(get(raw, "param_info"))
        .iter()
        .map(|p| {
            json!({
                "identifier": or_else(get(p, "identifier"), json!("")),
                "type": or_else(get(p, "type"), json!("string")),
                "default": nul(get(p, "default")),
                "nullable": get(p, "nullable") == Some(&Value::Bool(true)),
            })
        })
        .collect();
    m.insert("param_info".into(), Value::Array(params));
    Value::Object(m)
}

fn query_of(data: &Value) -> &Value {
    match get(data, "query") {
        Some(q) if truthy(q) => q,
        _ => data,
    }
}

async fn guarded<F>(ctx: &Ctx, action: &str, rate: bool, f: F) -> R
where
    F: std::future::Future<Output = anyhow::Result<Out>>,
{
    if let Some(e) = require_admin(&ctx.site) {
        return Ok(e);
    }
    if rate {
        rate_limit("query", 1000).await;
    }
    Ok(f.await
        .unwrap_or_else(|e| json_error(format!("{action}: {}", msg(&e)), None)))
}

pub async fn get_query(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    guarded(ctx, "Failed to get query", false, async {
        let (_, client) = ctx.site.ensure_selected()?;
        let data = client
            .get(&format!("/admin/plugins/explorer/queries/{id}.json"))
            .await?;
        Ok(json_response(transform_query_detail(query_of(&data))))
    })
    .await
}

pub async fn run_query(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    guarded(ctx, "Failed to run query", false, async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut payload = Map::new();
        if let Some(Value::Object(p)) = a.get("params") {
            if !p.is_empty() {
                payload.insert("params".into(), json!(json_text(&Value::Object(p.clone()))));
            }
        }
        if let Some(l) = a.get("limit") {
            payload.insert("limit".into(), l.clone());
        }
        if a.flag("explain") {
            payload.insert("explain".into(), json!(true));
        }
        let data = client
            .post(
                &format!("/admin/plugins/explorer/queries/{id}/run.json"),
                Value::Object(payload),
            )
            .await?;
        let rows = get(&data, "rows");
        let rows_len = match rows {
            Some(Value::Array(r)) => Some(json!(r.len())),
            Some(Value::String(s)) => Some(json!(s.encode_utf16().count())),
            _ => None,
        };
        let mut m = Map::new();
        m.insert(
            "columns".into(),
            if is_array(get(&data, "columns")) {
                get(&data, "columns").cloned().unwrap()
            } else {
                json!([])
            },
        );
        m.insert(
            "rows".into(),
            if is_array(rows) {
                rows.cloned().unwrap()
            } else {
                json!([])
            },
        );
        m.insert(
            "result_count".into(),
            coal_or(&[get(&data, "result_count"), rows_len.as_ref()], json!(0)),
        );
        m.insert(
            "duration_ms".into(),
            coal_or(&[get(&data, "duration")], json!(0)),
        );
        if truthy_opt(get(&data, "explain")) {
            m.insert("explain".into(), get(&data, "explain").cloned().unwrap());
        }
        if let Some(rel) = get(&data, "relations") {
            let non_empty = match rel {
                Value::Object(o) => !o.is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::String(s) => !s.is_empty(),
                _ => false,
            };
            if truthy(rel) && non_empty {
                m.insert("relations".into(), rel.clone());
            }
        }
        Ok(json_response(Value::Object(m)))
    })
    .await
}

pub async fn create_query(ctx: &Ctx, a: &Args) -> R {
    guarded(ctx, "Failed to create query", true, async {
        let (_, client) = ctx.site.ensure_selected()?;
        let payload = json!({
            "query": {
                "name": a.str("name").unwrap_or_default(),
                "sql": a.str("sql").unwrap_or_default(),
                "description": a.get("description").filter(|d| truthy(d)).cloned().unwrap_or(json!("")),
                "group_ids": a.get("group_ids").filter(|d| truthy(d)).cloned().unwrap_or(json!([])),
            }
        });
        let data = client.post("/admin/plugins/explorer/queries.json", payload).await?;
        Ok(json_response(transform_query_detail(query_of(&data))))
    })
    .await
}

pub async fn update_query(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    guarded(ctx, "Failed to update query", true, async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut upd = Map::new();
        for k in ["name", "sql", "description", "group_ids"] {
            if let Some(v) = a.get(k) {
                upd.insert(k.into(), v.clone());
            }
        }
        if upd.is_empty() {
            return Ok(json_error("No fields to update", None));
        }
        let data = client
            .put(
                &format!("/admin/plugins/explorer/queries/{id}.json"),
                json!({ "query": upd }),
            )
            .await?;
        Ok(json_response(transform_query_detail(query_of(&data))))
    })
    .await
}

pub async fn delete_query(ctx: &Ctx, a: &Args) -> R {
    let id = a.i64("id").unwrap_or(0);
    guarded(ctx, "Failed to delete query", true, async {
        let (_, client) = ctx.site.ensure_selected()?;
        client
            .delete(&format!("/admin/plugins/explorer/queries/{id}.json"), None)
            .await?;
        Ok(json_response(json!({ "deleted": true, "id": id })))
    })
    .await
}
