//! Analytics (tools/builtin/analytics/*) and AI insights (tools/builtin/ai_insights/*).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::projections::{project_post, project_search_topic, project_side_loads};
use crate::ctx::Ctx;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

async fn fetch_report_catalog(ctx: &Ctx) -> anyhow::Result<Value> {
    let (base, client) = ctx.site.ensure_selected()?;
    with_rate_limit(
        &format!("discourse-api:{base}"),
        200,
        client.get_cached("/admin/reports.json", 60_000),
    )
    .await
}

fn project_report_catalog(data: &Value) -> Vec<Value> {
    arr(get(data, "reports"))
        .iter()
        .map(|r| {
            let f = |k: &str| coal_or(&[get(r, k)], Value::Null);
            obj(vec![
                ("type", f("type")),
                ("title", f("title")),
                ("description", f("description")),
                ("description_link", f("description_link")),
                ("plugin", f("plugin")),
                ("plugin_display_name", f("plugin_display_name")),
            ])
        })
        .collect()
}

pub async fn list_reports(ctx: &Ctx, _a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    match fetch_report_catalog(ctx).await {
        Ok(data) => {
            let reports = project_report_catalog(&data);
            let total = reports.len();
            Ok(json_response(
                json!({ "reports": reports, "meta": { "total": total, "cached_seconds": 60 } }),
            ))
        }
        Err(e) => Ok(upstream_error("Failed to list reports", &e)),
    }
}

pub async fn get_report(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let report_type = a.string("report_type").unwrap_or_default();
    let res: anyhow::Result<Out> = async {
        let visible = project_report_catalog(&fetch_report_catalog(ctx).await?);
        if !visible.iter().any(|r| get(r, "type").and_then(Value::as_str) == Some(report_type.as_str())) {
            return Ok(json_error(
                "Report is not present in the visible report catalog",
                Some(json!({ "code": "report_not_discovered", "report_type": report_type })),
            ));
        }
        let mut p = Params::new();
        for k in ["start_date", "end_date", "facets", "limit", "cache"] {
            match a.get(k) {
                None | Some(Value::Null) => {}
                Some(Value::Array(items)) => {
                    for i in items {
                        p.append(&format!("{k}[]"), js_string(i));
                    }
                }
                Some(v) => {
                    p.set(k, js_string(v));
                }
            }
        }
        if let Some(f) = a.get("filters") {
            let mut f = f.clone();
            js_key_order(&mut f);
            if let Value::Object(m) = f {
                for (k, v) in m {
                    match v {
                        Value::Array(items) => {
                            for i in items {
                                p.append(&format!("filters[{k}][]"), js_string(&i));
                            }
                        }
                        v => {
                            p.set(&format!("filters[{k}]"), js_string(&v));
                        }
                    }
                }
            }
        }
        let suffix = if p.is_empty() { String::new() } else { format!("?{}", p.encode()) };
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, &format!("/admin/reports/{report_type}.json{suffix}")).await?;
        let report = coal_or(&[get(&data, "report"), Some(&data)], Value::Null);
        Ok(json_response(json!({
            "report": report,
            "meta": { "discovered": true, "cache_requested": a.get("cache").cloned().unwrap_or(json!(false)) }
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error(&format!("Failed to get report {report_type}"), &e)))
}

fn spread_any(v: &Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m.clone(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, x)| (i.to_string(), x.clone()))
            .collect(),
        Value::String(s) => s
            .chars()
            .enumerate()
            .map(|(i, c)| (i.to_string(), Value::String(c.to_string())))
            .collect(),
        _ => Map::new(),
    }
}

pub async fn get_support_dashboard(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let qs = query_string(&[
            ("start_date", a.get("start_date").cloned()),
            ("end_date", a.get("end_date").cloned()),
            ("category_ids", a.get("category_ids").cloned()),
        ]);
        let data = paced_get(
            &base,
            &client,
            &format!("/admin/plugins/solved/dashboard-support.json{qs}"),
        )
        .await?;
        let mut m = spread_any(&data);
        m.insert(
            "semantics".into(),
            json!({
                "resolved": "has an accepted answer",
                "in_progress": "unsolved with at least one qualifying regular reply",
                "unanswered": "unsolved with no qualifying regular reply",
                "cache_minutes": 30
            }),
        );
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        plugin_error("Failed to get support dashboard", "discourse-solved", &e)
    }))
}

pub async fn ai_get_topic_summary(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.get("topic_id").cloned().unwrap_or(Value::Null);
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let path = format!(
            "/discourse-ai/summarization/t/{}.json",
            js_string(&topic_id)
        );
        let data = with_rate_limit(
            &format!("discourse-api:{base}"),
            200,
            client.get_cached(&path, 60_000),
        )
        .await?;
        let summary = coal_or(&[get(&data, "ai_topic_summary"), Some(&data)], json!({}));
        let f = |k: &str| coal_or(&[get(&summary, k)], Value::Null);
        Ok(json_response(obj(vec![
            ("topic_id", topic_id.clone()),
            (
                "summarized_text",
                bounded(get(&summary, "summarized_text"), ctx.max_read()),
            ),
            ("algorithm", f("algorithm")),
            ("outdated", f("outdated")),
            ("new_posts_since_summary", f("new_posts_since_summary")),
            ("updated_at", f("updated_at")),
            ("can_regenerate", f("can_regenerate")),
            ("source", json!("discourse_ai_cached_summary")),
        ])))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        plugin_error(
            &format!(
                "Failed to get AI summary for topic {}",
                js_string(&topic_id)
            ),
            "discourse-ai",
            &e,
        )
    }))
}

pub async fn ai_semantic_search(ctx: &Ctx, a: &Args) -> R {
    let query = a.string("query").unwrap_or_default();
    let hyde = a.get("hyde").cloned();
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let qs = query_string(&[("q", Some(json!(query))), ("hyde", hyde.clone())]);
        let data = paced_get(&base, &client, &format!("/discourse-ai/embeddings/semantic-search.json{qs}")).await?;
        let mut m = Map::new();
        m.insert(
            "posts".into(),
            Value::Array(arr(get(&data, "posts")).iter().map(|p| project_post(p, ctx.max_read(), false)).collect()),
        );
        m.insert("topics".into(), Value::Array(arr(get(&data, "topics")).iter().map(project_search_topic).collect()));
        m.extend(project_side_loads(&data));
        m.insert(
            "meta".into(),
            json!({
                "term": coal_or(&[get(&data, "term")], json!(query)),
                "has_more": null,
                "upstream_more_full_page_results": coal_or(&[get(&data, "more_full_page_results")], Value::Null),
                "exhaustive": false,
                "cursor": null,
                "hyde": if hyde == Some(json!(false)) { "disabled" } else { "site_default" },
            }),
        );
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| plugin_error("Semantic search failed", "discourse-ai", &e)))
}

pub async fn ai_list_sentiment_posts(ctx: &Ctx, a: &Args) -> R {
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let limit = a.get("limit").cloned().unwrap_or(json!(50));
    let offset = a.get("offset").cloned().unwrap_or(json!(0));
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let qs = query_string(&[
            ("group_by", a.get("group_by").cloned()),
            ("group_value", a.get("group_value").cloned()),
            ("start_date", a.get("start_date").cloned()),
            ("end_date", a.get("end_date").cloned()),
            ("limit", Some(limit.clone())),
            ("offset", Some(offset.clone())),
        ]);
        let data = paced_get(
            &base,
            &client,
            &format!("/discourse-ai/sentiment/posts{qs}"),
        )
        .await?;
        let posts: Vec<Value> = arr(get(&data, "posts"))
            .iter()
            .map(|p| {
                let f = |k: &str| coal_or(&[get(p, k)], Value::Null);
                obj(vec![
                    ("id", f("post_id")),
                    ("topic_id", f("topic_id")),
                    ("topic_title", f("topic_title")),
                    ("post_number", f("post_number")),
                    ("username", f("username")),
                    ("name", f("name")),
                    ("category_id", f("category_id")),
                    ("created_at", f("created_at")),
                    ("excerpt", bounded(get(p, "excerpt"), ctx.max_read())),
                    ("truncated", f("truncated")),
                    ("sentiment", f("sentiment")),
                ])
            })
            .collect();
        let returned = posts.len();
        Ok(json_response(json!({
            "posts": posts,
            "meta": {
                "limit": limit, "offset": offset, "returned": returned,
                "has_more": get(&data, "has_more") == Some(&json!(true)),
                "next_offset": coal_or(&[get(&data, "next_offset")], Value::Null),
                "classification_source": "discourse_ai_active_sentiment_model"
            }
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| plugin_error("Failed to list sentiment posts", "discourse-ai", &e)))
}
