//! Activity toolset reads (topics/get_post_replies.ts, list_latest_posts.ts,
//! get_topic_view_stats.ts, users/get_user_summary.ts, list_directory_items.ts).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::projections::*;
use crate::ctx::Ctx;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

pub async fn get_post_replies(ctx: &Ctx, a: &Args) -> R {
    let post_id = a.i64("post_id").unwrap_or(0);
    let mode = a.str("mode").unwrap_or("reply_ids").to_string();
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let p = match mode.as_str() {
            "reply_ids" => format!("/posts/{post_id}/reply-ids.json"),
            "reply_history" => format!("/posts/{post_id}/reply-history.json"),
            _ => format!("/posts/{post_id}/replies.json{}", query_string(&[("after", a.get("after_post_number").cloned())])),
        };
        let data = paced_get(&base, &client, &p).await?;
        if mode == "reply_ids" {
            let replies: Vec<Value> = arr(Some(&data))
                .iter()
                .map(|i| json!({ "id": nul(get(i, "id")), "level": nul(get(i, "level")) }))
                .collect();
            let n = replies.len();
            return Ok(json_response(json!({
                "post_id": post_id, "mode": mode, "replies": replies,
                "meta": { "returned": n, "exhaustive": false, "upstream_bounded": "recursive descendants up to depth 1000" },
            })));
        }
        let rows = arr(Some(&data));
        let direct = mode == "direct_replies";
        Ok(json_response(json!({
            "post_id": post_id,
            "mode": mode,
            "posts": rows.iter().map(|p| project_post(p, ctx.max_read(), true)).collect::<Vec<_>>(),
            "meta": {
                "returned": rows.len(),
                "has_more": null,
                "page_was_full": if direct { json!(rows.len() == 20) } else { Value::Null },
                "upstream_limit": if direct { json!(20) } else { json!("site max_reply_history") },
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        upstream_error(&format!("Failed to get replies for post {post_id}"), &e)
    }))
}

pub async fn list_latest_posts(ctx: &Ctx, a: &Args) -> R {
    let before = a.get("before_post_id").cloned();
    let replies_only = a.flag("replies_only");
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(
            &base,
            &client,
            &format!("/posts.json{}", query_string(&[("before", before.clone())])),
        )
        .await?;
        let upstream = arr(get(&data, "latest_posts"));
        let rows: Vec<&Value> = upstream
            .iter()
            .filter(|p| {
                !replies_only
                    || coal(&[get(p, "post_number")])
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0)
                        > 1.0
            })
            .collect();
        let next = if upstream.is_empty() {
            Value::Null
        } else {
            nul(upstream.last().and_then(|p| get(p, "id")))
        };
        Ok(json_response(json!({
            "posts": rows.iter().map(|p| project_post(p, ctx.max_read(), true)).collect::<Vec<_>>(),
            "meta": {
                "before_post_id": before.clone().unwrap_or(Value::Null),
                "upstream_page_size": 50,
                "upstream_returned": upstream.len(),
                "returned": rows.len(),
                "has_more": null,
                "page_was_full": upstream.len() == 50,
                "next_before_post_id": next,
                "replies_only_projection": replies_only,
                "anonymous_cache_seconds": 60,
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list latest posts", &e)))
}

pub async fn get_topic_view_stats(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let from = a.get("from").cloned();
    let to = a.get("to").cloned();
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let p = format!("/t/{topic_id}/view-stats.json{}", query_string(&[("from", from.clone()), ("to", to.clone())]));
        let data = paced_get(&base, &client, &p).await?;
        let source: &[Value] = if data.is_array() {
            arr(Some(&data))
        } else if is_array(get(&data, "stats")) {
            arr(get(&data, "stats"))
        } else {
            arr(get(&data, "topic_view_stats"))
        };
        let mut rows: Vec<Value> = source
            .iter()
            .map(|r| {
                json!({
                    "viewed_at": coal_or(&[get(r, "viewed_at"), get(r, "date")], Value::Null),
                    "views": coal_or(&[get(r, "views"), get(r, "count")], json!(0)),
                })
            })
            .collect();
        rows.sort_by_key(|r| js_string(&r["viewed_at"]));
        let n = rows.len();
        let range = if truthy_opt(from.as_ref()) || truthy_opt(to.as_ref()) { Value::Null } else { json!(30) };
        Ok(json_response(json!({
            "topic_id": topic_id,
            "view_stats": rows,
            "meta": {
                "from": from.clone().unwrap_or(Value::Null), "to": to.clone().unwrap_or(Value::Null),
                "default_range_days": range, "upstream_max_rows": 300, "returned": n,
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        upstream_error(
            &format!("Failed to get view stats for topic {topic_id}"),
            &e,
        )
    }))
}

fn list_of<'a>(v: &'a Value, keys: &[&str]) -> &'a [Value] {
    for k in keys {
        if let Some(x) = get(v, k).filter(|x| !x.is_null()) {
            return arr(Some(x));
        }
    }
    &[]
}

pub async fn get_user_summary(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let data = paced_get(&base, &client, &format!("/u/{}/summary.json", encode_component(&username))).await?;
        let summary = coal_or(&[get(&data, "user_summary"), Some(&data)], json!({}));
        let mut r = Map::new();
        r.insert("username".into(), coal_or(&[get(&summary, "username")], json!(username)));
        for k in [
            "likes_given", "likes_received", "topics_entered", "posts_read_count", "days_visited", "topic_count", "post_count",
            "time_read", "recent_time_read", "bookmark_count", "can_see_summary_stats", "can_see_user_actions",
        ] {
            r.insert(k.into(), nul(get(&summary, k)));
        }
        r.insert(
            "top_topics".into(),
            Value::Array(list_of(&summary, &["top_topics", "topics"]).iter().map(project_search_topic).collect()),
        );
        let max = ctx.max_read();
        let replies: Vec<Value> = list_of(&summary, &["top_replies", "replies"])
            .iter()
            .map(|row| {
                let t = coal_nn(&[get(row, "topic")]).unwrap_or_else(|| row.clone());
                let mut m = into_map(project_search_topic(&t));
                m.insert("post_id".into(), coal_or(&[get(row, "post_id"), get(row, "id")], Value::Null));
                for k in ["post_number", "like_count", "created_at"] {
                    m.insert(k.into(), nul(get(row, k)));
                }
                m.insert("excerpt".into(), bounded(get(row, "excerpt"), max));
                Value::Object(m)
            })
            .collect();
        r.insert("top_replies".into(), Value::Array(replies));
        let links: Vec<Value> = list_of(&summary, &["top_links", "links"])
            .iter()
            .map(|l| {
                json!({
                    "url": nul(get(l, "url")), "title": nul(get(l, "title")), "clicks": nul(get(l, "clicks")),
                    "topic": project_search_topic(get(l, "topic").unwrap_or(&Value::Null)),
                    "post_number": nul(get(l, "post_number")),
                })
            })
            .collect();
        r.insert("top_links".into(), Value::Array(links));
        for k in ["most_liked_by_users", "most_liked_users", "most_replied_to_users"] {
            let users: Vec<Value> = list_of(&summary, &[k])
                .iter()
                .map(|u| {
                    let mut m = into_map(project_slim_user(u));
                    m.insert("count".into(), nul(get(u, "count")));
                    Value::Object(m)
                })
                .collect();
            r.insert(k.into(), Value::Array(users));
        }
        for k in ["top_categories", "badges"] {
            r.insert(k.into(), if is_array(get(&summary, k)) { summary[k].clone() } else { json!([]) });
        }
        Ok(json_response(Value::Object(r)))
    }
    .await;
    Ok(
        res.unwrap_or_else(|e| {
            upstream_error(&format!("Failed to get summary for {username}"), &e)
        }),
    )
}

pub async fn list_directory_items(ctx: &Ctx, a: &Args) -> R {
    let page = a.i64("page").unwrap_or(0);
    let limit = a.i64("limit").unwrap_or(50);
    let res: anyhow::Result<Out> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let mut q = Params::new();
        q.set("period", a.str("period").unwrap_or_default());
        q.set("page", page.to_string());
        q.set("limit", limit.to_string());
        if let Some(o) = a.str("order").filter(|s| !s.is_empty()) {
            q.set("order", o);
        }
        if a.bool("ascending") == Some(true) {
            q.set("asc", "true");
        }
        for k in ["group", "name", "username"] {
            if let Some(v) = a.str(k).filter(|s| !s.is_empty()) {
                q.set(k, v);
            }
        }
        if let Some(g) = a.strings("exclude_groups").filter(|v| !v.is_empty()) {
            q.set("exclude_groups", g.join("|"));
        }
        if let Some(u) = a.strings("exclude_usernames").filter(|v| !v.is_empty()) {
            q.set("exclude_usernames", u.join(","));
        }
        let data = paced_get(
            &base,
            &client,
            &format!("/directory_items.json?{}", q.encode()),
        )
        .await?;
        let rows: Vec<Value> = arr(get(&data, "directory_items"))
            .iter()
            .map(|i| {
                let user = get(i, "user").cloned().unwrap_or(Value::Null);
                let mut m = Map::new();
                m.insert(
                    "id".into(),
                    coal_or(&[get(i, "id"), get(&user, "id")], Value::Null),
                );
                m.insert("user".into(), project_slim_user(&user));
                for k in [
                    "likes_received",
                    "likes_given",
                    "topics_entered",
                    "days_visited",
                    "posts_read",
                    "topic_count",
                    "post_count",
                    "time_read",
                ] {
                    m.insert(k.into(), nul(get(i, k)));
                }
                Value::Object(m)
            })
            .collect();
        let meta = coal_or(&[get(&data, "meta")], json!({}));
        let more = truthy_opt(get(&meta, "load_more_directory_items"));
        let n = rows.len();
        Ok(json_response(json!({
            "directory_items": rows,
            "meta": {
                "page": page, "limit": limit, "returned": n,
                "total": nul(get(&meta, "total_rows_directory_items")),
                "has_more": more,
                "next_page": if more { json!(page + 1) } else { Value::Null },
                "last_updated_at": nul(get(&meta, "last_updated_at")),
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list directory items", &e)))
}
