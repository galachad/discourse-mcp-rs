//! Site selection, search, topic/post reads, users and chat
//! (select_site.ts, search.ts, filter_topics.ts, read_topic.ts, read_post.ts,
//! topics/read_topic_posts.ts, search/search_posts.ts, get_user.ts,
//! list_user_posts.ts, list_users.ts, users/list_user_actions.ts,
//! get_chat_messages.ts).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::projections::*;
use crate::ctx::{Ctx, ToolsMode};
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

pub async fn select_site(ctx: &Ctx, a: &Args) -> R {
    let site = a.str("site").unwrap_or_default();
    let res: anyhow::Result<Value> = async {
        let (base, client) = ctx.site.build_client(site)?;
        let about = client.get("/about.json").await?;
        let title = or([
            path(&about, &["about", "title"]),
            get(&about, "title"),
            Some(&Value::String(base.clone())),
        ]);
        ctx.site.select(&base)?;
        if ctx.opts.tools_mode != ToolsMode::DiscourseApiOnly {
            crate::remote::try_register(ctx).await;
        }
        Ok(json!({ "site": base, "title": title }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to select site: {}", msg(&e)), None),
    })
}

pub async fn search(ctx: &Ctx, a: &Args) -> R {
    let query = a.str("query").unwrap_or_default();
    let max = a.i64("max_results").unwrap_or(10).max(0) as usize;
    let (_, client) = ctx.site.ensure_selected()?;
    let mut q = Params::new();
    q.set("expanded", "true");
    q.set("q", ctx.search_query(query));
    match client.get(&format!("/search.json?{}", q.encode())).await {
        Ok(data) => {
            let topics = arr(get(&data, "topics"));
            let results: Vec<Value> = topics
                .iter()
                .take(max)
                .map(|t| {
                    obj(vec![
                        ("id", nul(get(t, "id"))),
                        ("slug", nul(get(t, "slug"))),
                        ("title", nul(get(t, "title"))),
                    ])
                })
                .collect();
            let total = results.len();
            Ok(json_response(paginated(
                "results",
                results,
                json!({ "total": total, "has_more": topics.len() > max }),
            )))
        }
        Err(e) => Ok(json_error(format!("Search failed: {}", msg(&e)), None)),
    }
}

fn authoritative_total(data: &Value, list: &Value) -> Option<Value> {
    for v in [
        get(list, "total"),
        get(list, "total_count"),
        get(data, "total"),
        get(data, "total_count"),
    ] {
        if is_finite_number(v) {
            return v.cloned();
        }
    }
    None
}

pub async fn filter_topics(ctx: &Ctx, a: &Args) -> R {
    let view = a.str("view").unwrap_or("filtered").to_string();
    let page = a.i64("page").unwrap_or(0);
    let per_page = a.i64("per_page").unwrap_or(20);
    let trimmed = a.str("filter").map(|f| f.trim().to_string());
    let has_filter = trimmed.as_deref().map(|f| !f.is_empty()).unwrap_or(false);
    if view == "filtered" && !has_filter {
        return Ok(validation_error(
            "filter",
            "A nonblank filter is required for the filtered view",
        ));
    }
    if view != "filtered" && has_filter {
        return Ok(validation_error(
            "filter",
            "filter is only supported by the filtered view",
        ));
    }
    if view != "top" && a.has("top_period") {
        return Ok(validation_error(
            "top_period",
            "top_period is only supported by the top view",
        ));
    }
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut p = Params::new();
        let mut period = Value::Null;
        let path = if view == "filtered" {
            p.set("q", trimmed.clone().unwrap_or_default());
            p.set("page", page.to_string());
            p.set("per_page", per_page.to_string());
            format!("/filter.json?{}", p.encode())
        } else {
            let pr = if view == "hot" {
                "daily".to_string()
            } else {
                a.str("top_period").unwrap_or("weekly").to_string()
            };
            period = json!(pr);
            p.set("period", pr);
            p.set("page", page.to_string());
            p.set("per_page", per_page.to_string());
            format!("/top.json?{}", p.encode())
        };
        let data = client.get(&path).await?;
        let list = coalesce([def(&data, "topic_list")]);
        let list = if list.is_null() { data.clone() } else { list };
        let upstream = arr(get(&list, "topics"));
        let cont = truthy(&coalesce([
            def(&list, "more_topics_url"),
            def(&list, "more_url"),
            def(&data, "more_topics_url"),
            def(&data, "more_url"),
        ]));
        let extra = upstream.len() as i64 > per_page;
        let results: Vec<Value> = upstream
            .iter()
            .take(per_page.max(0) as usize)
            .map(project_list_topic)
            .collect();
        let mut meta = Map::new();
        meta.insert("view".into(), json!(view));
        meta.insert("top_period".into(), period);
        meta.insert("page".into(), json!(page));
        meta.insert("per_page".into(), json!(per_page));
        meta.insert("returned".into(), json!(results.len()));
        meta.insert("has_more".into(), json!(cont || extra));
        if let Some(t) = authoritative_total(&data, &list) {
            meta.insert("total".into(), t);
        }
        Ok(json!({ "results": results, "meta": meta }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to discover topics: {}", msg(&e)), None),
    })
}

fn post_number(p: &Value) -> i64 {
    let v = get(p, "post_number");
    if truthy_opt(v) {
        i64v(v).unwrap_or(0)
    } else {
        0
    }
}

pub async fn read_topic(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let post_limit = a.i64("post_limit").unwrap_or(5).max(0) as usize;
    let start = a.i64("start_post_number").unwrap_or(1);
    let res: anyhow::Result<Value> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let limit = ctx.max_read();
        let mut current = start;
        let mut fetched: Vec<Value> = Vec::new();
        let mut topic_data = Value::Null;
        for i in 0..10 {
            if fetched.len() >= post_limit {
                break;
            }
            let url = if current > 1 {
                format!("/t/{topic_id}.json?post_number={current}&include_raw=true")
            } else {
                format!("/t/{topic_id}.json?include_raw=true")
            };
            let data = with_rate_limit(&format!("discourse-api:{base}"), 200, client.get(&url)).await?;
            if i == 0 {
                topic_data = data.clone();
            }
            let mut stream: Vec<Value> = arr(path(&data, &["post_stream", "posts"])).to_vec();
            stream.sort_by_key(post_number);
            let filtered: Vec<Value> = stream.into_iter().filter(|p| post_number(p) >= current).collect();
            for p in &filtered {
                if fetched.len() >= post_limit {
                    break;
                }
                let raw_src = or([get(p, "raw"), get(p, "cooked"), get(p, "excerpt"), Some(&json!(""))]);
                let mut m = Map::new();
                insert_some(&mut m, "id", get(p, "id").cloned());
                insert_some(&mut m, "post_number", get(p, "post_number").cloned());
                insert_some(&mut m, "username", get(p, "username").cloned());
                insert_some(&mut m, "created_at", get(p, "created_at").cloned());
                m.insert("raw".into(), json!(slice_chars(&js_string(&raw_src), limit)));
                copy_if_present(&mut m, p, "accepted_answer");
                copy_if_present(&mut m, p, "topic_accepted_answer");
                fetched.push(Value::Object(m));
            }
            if filtered.is_empty() {
                break;
            }
            let last = filtered.last().map(post_number).unwrap_or(0);
            current = (if last != 0 { last } else { current }) + 1;
        }
        let posts_count = or_else(get(&topic_data, "posts_count"), json!(fetched.len()));
        let mut m = Map::new();
        m.insert("id".into(), json!(topic_id));
        m.insert("title".into(), or_else(get(&topic_data, "title"), json!(format!("Topic {topic_id}"))));
        m.insert("slug".into(), or_else(get(&topic_data, "slug"), json!(topic_id.to_string())));
        m.insert("category_id".into(), or_else(get(&topic_data, "category_id"), Value::Null));
        m.insert("tags".into(), if is_array(get(&topic_data, "tags")) { topic_data["tags"].clone() } else { json!([]) });
        m.insert("posts_count".into(), posts_count);
        for (k, v) in project_topic_assignments(&topic_data) {
            m.insert(k, v);
        }
        copy_if_present(&mut m, &topic_data, "has_accepted_answer");
        if let Some(aa) = get(&topic_data, "accepted_answers") {
            let v = match aa {
                Value::Array(items) => Value::Array(items.iter().map(|p| project_post(p, limit, true)).collect()),
                other => other.clone(),
            };
            m.insert("accepted_answers".into(), v);
        }
        let pc = num(get(&topic_data, "posts_count")).filter(|v| *v != 0.0).unwrap_or(0.0);
        m.insert("posts".into(), Value::Array(fetched.clone()));
        m.insert(
            "meta".into(),
            json!({ "start_post": start, "returned": fetched.len(), "has_more": pc > (start as f64 + fetched.len() as f64 - 1.0) }),
        );
        Ok(Value::Object(m))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(
            format!("Failed to read topic {topic_id}: {}", msg(&e)),
            None,
        ),
    })
}

pub async fn read_post(ctx: &Ctx, a: &Args) -> R {
    let post_id = a.i64("post_id").unwrap_or(0);
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let data = client
            .get_cached(&format!("/posts/{post_id}.json?include_raw=true"), 10_000)
            .await?;
        let limit = ctx.max_read();
        let raw = js_string(&or([
            get(&data, "raw"),
            get(&data, "cooked"),
            Some(&json!("")),
        ]));
        let mut m = Map::new();
        m.insert("id".into(), or_else(get(&data, "id"), json!(post_id)));
        for k in [
            "topic_id",
            "topic_slug",
            "post_number",
            "username",
            "created_at",
        ] {
            m.insert(k.into(), or_else(get(&data, k), Value::Null));
        }
        m.insert("raw".into(), json!(slice_chars(&raw, limit)));
        m.insert("truncated".into(), json!(char_len(&raw) > limit));
        copy_if_present(&mut m, &data, "accepted_answer");
        copy_if_present(&mut m, &data, "topic_accepted_answer");
        Ok(Value::Object(m))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to read post {post_id}: {}", msg(&e)), None),
    })
}

pub async fn read_topic_posts(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let mode = a.str("selection_mode").unwrap_or_default().to_string();
    // Discriminated-union validation (strict per mode).
    let allowed: &[&str] = match mode.as_str() {
        "latest" | "earliest" => &["limit", "replies_only"],
        "post_ids" => &["post_ids"],
        "around_post" => &["post_number", "limit"],
        "usernames" => &["usernames", "limit", "replies_only"],
        _ => &[],
    };
    let mut issues = Vec::new();
    for (k, v) in &a.0 {
        if k == "topic_id" || k == "selection_mode" || v.is_null() {
            continue;
        }
        if !allowed.contains(&k.as_str()) {
            issues.push(("(root)".to_string(), format!("Unrecognized key: \"{k}\"")));
        }
    }
    let required = match mode.as_str() {
        "post_ids" => Some("post_ids"),
        "around_post" => Some("post_number"),
        "usernames" => Some("usernames"),
        _ => None,
    };
    if let Some(r) = required {
        if a.get(r).is_none() {
            issues.insert(0, (r.to_string(), "Required".to_string()));
        }
    }
    if !issues.is_empty() {
        return Ok(validation_issues(issues));
    }
    let res: anyhow::Result<Value> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let key = format!("discourse-api:{base}");
        let has_limit = matches!(mode.as_str(), "latest" | "earliest" | "around_post" | "usernames");
        let limit = if has_limit { a.i64("limit").unwrap_or(20) } else { 50 } as usize;
        let mut stream_ids: Option<Vec<i64>> = None;
        let mut selected: Option<Vec<i64>> = None;
        let posts_url;
        if mode == "post_ids" {
            let ids = a.ints("post_ids").unwrap_or_default();
            posts_url = format!("/t/{topic_id}/posts.json{}", query_string(&[("post_ids", Some(json!(ids))), ("include_raw", Some(json!(true)))]));
            selected = Some(ids);
        } else if mode == "around_post" {
            posts_url = format!(
                "/t/{topic_id}/posts.json{}",
                query_string(&[("post_number", a.get("post_number").cloned()), ("include_raw", Some(json!(true)))])
            );
        } else {
            let usernames = if mode == "usernames" { a.strings("usernames").map(|u| json!(u.join(","))) } else { None };
            let topic = with_rate_limit(&key, 200, client.get(&format!("/t/{topic_id}.json{}", query_string(&[("username_filters", usernames)])))).await?;
            let stream: Vec<Value> = match path(&topic, &["post_stream", "stream"]).filter(|v| !v.is_null()) {
                Some(s) => arr(Some(s)).to_vec(),
                None => arr(path(&topic, &["post_stream", "posts"])).iter().map(|p| nul(get(p, "id"))).collect(),
            };
            let ids: Vec<i64> = stream.iter().filter(|v| is_integer(Some(v))).filter_map(|v| i64v(Some(v))).collect();
            let mut cand = ids.clone();
            if a.flag("replies_only") && !cand.is_empty() {
                cand.remove(0);
            }
            let sel: Vec<i64> = if mode == "latest" {
                cand[cand.len().saturating_sub(limit)..].to_vec()
            } else {
                cand.into_iter().take(limit).collect()
            };
            stream_ids = Some(ids);
            if sel.is_empty() {
                return Ok(json!({
                    "topic_id": topic_id, "selection_mode": mode, "posts": [],
                    "meta": { "visible_stream_size": stream_ids.as_ref().map(Vec::len).unwrap_or(0), "selected": 0, "returned": 0, "max_requests": 2, "actual_requests": 1, "exhaustive": false }
                }));
            }
            posts_url = format!("/t/{topic_id}/posts.json{}", query_string(&[("post_ids", Some(json!(sel))), ("include_raw", Some(json!(true)))]));
            selected = Some(sel);
        }
        let data = with_rate_limit(&key, 200, client.get(&posts_url)).await?;
        let mut posts: Vec<Value> = arr(path(&data, &["post_stream", "posts"])).to_vec();
        if mode == "around_post" {
            posts.truncate(limit);
        }
        if let Some(sel) = &selected {
            let order = |p: &Value| i64v(get(p, "id")).and_then(|id| sel.iter().position(|x| *x == id));
            posts.retain(|p| order(p).is_some());
            posts.sort_by_key(|p| order(p).unwrap_or(0));
        } else {
            posts.sort_by_key(|p| i64v(get(p, "post_number")).unwrap_or(0));
        }
        let returned = posts.len();
        let projected: Vec<Value> = posts.iter().map(|p| project_post(p, ctx.max_read(), true)).collect();
        Ok(json!({
            "topic_id": topic_id,
            "selection_mode": mode,
            "posts": projected,
            "meta": {
                "visible_stream_size": stream_ids.as_ref().map(|s| json!(s.len())).unwrap_or(Value::Null),
                "selected": selected.as_ref().map(Vec::len).unwrap_or(returned),
                "returned": returned,
                "max_requests": if mode == "post_ids" || mode == "around_post" { 1 } else { 2 },
                "exhaustive": false,
            }
        }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => upstream_error(&format!("Failed to read posts for topic {topic_id}"), &e),
    })
}

pub async fn search_posts(ctx: &Ctx, a: &Args) -> R {
    let query = a.str("query").unwrap_or_default().to_string();
    let page = a.i64("page").unwrap_or(1);
    let res: anyhow::Result<Value> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let mut q = Params::new();
        q.set("expanded", "true");
        q.set("q", ctx.search_query(&query));
        q.set("page", page.to_string());
        let data = with_rate_limit(
            &format!("discourse-api:{base}"),
            200,
            client.get(&format!("/search.json?{}", q.encode())),
        )
        .await?;
        let posts: Vec<Value> = arr(get(&data, "posts"))
            .iter()
            .map(|p| project_post(p, ctx.max_read(), false))
            .collect();
        let mut m = Map::new();
        let returned = posts.len();
        m.insert("posts".into(), Value::Array(posts));
        m.insert(
            "topics".into(),
            Value::Array(
                arr(get(&data, "topics"))
                    .iter()
                    .map(project_search_topic)
                    .collect(),
            ),
        );
        for (k, v) in project_side_loads(&data) {
            m.insert(k, v);
        }
        m.insert(
            "meta".into(),
            json!({
                "page": page,
                "returned": returned,
                "has_more": get(&data, "more_full_page_results") == Some(&json!(true)),
                "exhaustive": false,
                "term": coalesce([def(&data, "term"), Some(&json!(query))]),
            }),
        );
        Ok(Value::Object(m))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => upstream_error("Post search failed", &e),
    })
}

pub async fn get_user(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let enc = encode_component(&username);
        let data = client.get(&format!("/u/{enc}.json")).await?;
        let user = or([get(&data, "user"), Some(&data)]);
        let mut m = Map::new();
        insert_some(&mut m, "id", get(&user, "id").cloned());
        m.insert(
            "username".into(),
            or_else(get(&user, "username"), json!(username)),
        );
        m.insert("name".into(), or_else(get(&user, "name"), Value::Null));
        m.insert("trust_level".into(), coalesce([def(&user, "trust_level")]));
        m.insert(
            "created_at".into(),
            or_else(get(&user, "created_at"), Value::Null),
        );
        m.insert(
            "bio".into(),
            if truthy_opt(get(&user, "bio_raw")) {
                json!(slice_chars(&js_string(&user["bio_raw"]), 500))
            } else {
                Value::Null
            },
        );
        m.insert("admin".into(), or_else(get(&user, "admin"), json!(false)));
        m.insert(
            "moderator".into(),
            or_else(get(&user, "moderator"), json!(false)),
        );
        let has_admin = require_admin(&ctx.site).is_none();
        if has_admin && ctx.opts.show_emails {
            let emails = client.get(&format!("/u/{enc}/emails.json")).await?;
            m.insert("email".into(), or_else(get(&emails, "email"), Value::Null));
        }
        Ok(Value::Object(m))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to get user {username}: {}", msg(&e)), None),
    })
}

/// `projectLegacyUserPost`.
pub fn project_legacy_user_post(action: &Value) -> Value {
    let mut m = Map::new();
    m.insert(
        "id".into(),
        coalesce([def(action, "post_id"), def(action, "id")]),
    );
    for k in ["topic_id", "post_number", "slug", "title", "created_at"] {
        insert_some(&mut m, k, get(action, k).cloned());
    }
    m.insert(
        "excerpt".into(),
        or_else(get(action, "excerpt"), Value::Null),
    );
    m.insert(
        "category_id".into(),
        or_else(get(action, "category_id"), Value::Null),
    );
    Value::Object(m)
}

pub async fn list_user_posts(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let page = a.i64("page").unwrap_or(0);
    let limit = a.i64("limit").unwrap_or(30);
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let offset = page * limit;
        let data = client
            .get(&format!(
                "/user_actions.json?offset={offset}&username={}&filter=4,5",
                encode_component(&username)
            ))
            .await?;
        let actions = arr(get(&data, "user_actions"));
        let posts: Vec<Value> = actions
            .iter()
            .take(limit as usize)
            .map(project_legacy_user_post)
            .collect();
        Ok(paginated(
            "posts",
            posts,
            json!({ "page": page, "limit": limit, "has_more": actions.len() as i64 >= limit }),
        ))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(
            format!("Failed to get posts for {username}: {}", msg(&e)),
            None,
        ),
    })
}

pub async fn list_users(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let query = a.str("query").filter(|s| !s.is_empty()).unwrap_or("active");
        let page = a.i64("page").unwrap_or(0);
        let mut p = Params::new();
        p.set("page", (page + 1).to_string());
        if let Some(f) = a.str("filter").filter(|s| !s.is_empty()) {
            p.set("filter", f);
        }
        if let Some(o) = a.str("order").filter(|s| !s.is_empty()) {
            p.set("order", o);
        }
        if a.flag("asc") {
            p.set("asc", "true");
        }
        if ctx.opts.show_emails {
            p.set("show_emails", "true");
        }
        let data = client
            .get(&format!("/admin/users/list/{query}.json?{}", p.encode()))
            .await?;
        if !data.is_array() && truthy(&data) {
            anyhow::bail!("(data || []).map is not a function");
        }
        let list = arr(Some(&data));
        let users: Vec<Value> = list
            .iter()
            .map(|u| {
                let mut m = Map::new();
                insert_some(&mut m, "id", get(u, "id").cloned());
                insert_some(&mut m, "username", get(u, "username").cloned());
                for k in ["name", "email", "avatar_template"] {
                    m.insert(k.into(), or_else(get(u, k), Value::Null));
                }
                m.insert(
                    "trust_level".into(),
                    coalesce([def(u, "trust_level"), Some(&json!(0))]),
                );
                m.insert(
                    "created_at".into(),
                    or_else(get(u, "created_at"), Value::Null),
                );
                m.insert(
                    "last_seen_at".into(),
                    or_else(get(u, "last_seen_at"), Value::Null),
                );
                for k in ["admin", "moderator", "suspended", "silenced"] {
                    m.insert(k.into(), coalesce([def(u, k), Some(&json!(false))]));
                }
                Value::Object(m)
            })
            .collect();
        Ok(json_response(paginated(
            "users",
            users,
            json!({ "page": page, "limit": 100, "has_more": list.len() >= 100 }),
        )))
    }
    .await;
    Ok(match res {
        Ok(v) => v,
        Err(e) => json_error(format!("Failed to list users: {}", msg(&e)), None),
    })
}

const USER_ACTION_TYPES: &[(&str, i64)] = &[
    ("likes", 1),
    ("was_liked", 2),
    ("topics", 4),
    ("replies", 5),
    ("responses", 6),
    ("mentions", 7),
    ("quotes", 9),
    ("edits", 11),
    ("private_messages_sent", 12),
    ("private_messages_received", 13),
    ("solved", 15),
    ("assigned", 16),
    ("linked", 17),
];

pub fn project_user_action(action: &Value, max_read: usize) -> Value {
    let t = i64v(get(action, "action_type"));
    let name = USER_ACTION_TYPES
        .iter()
        .find(|(_, id)| Some(*id) == t)
        .map(|(n, _)| *n)
        .unwrap_or("unknown");
    let mut m = Map::new();
    m.insert("action_type".into(), json!(name));
    m.insert(
        "action_type_id".into(),
        coalesce([def(action, "action_type")]),
    );
    m.insert("id".into(), coalesce([def(action, "id")]));
    m.insert(
        "post_id".into(),
        coalesce([def(action, "post_id"), def(action, "id")]),
    );
    for k in [
        "topic_id",
        "post_number",
        "username",
        "acting_username",
        "target_username",
        "slug",
        "title",
        "category_id",
        "created_at",
    ] {
        m.insert(k.into(), coalesce([def(action, k)]));
    }
    m.insert("excerpt".into(), bounded(get(action, "excerpt"), max_read));
    Value::Object(m)
}

pub async fn list_user_actions(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let offset = a.i64("offset").unwrap_or(0);
    let limit = a.i64("limit").unwrap_or(30);
    let res: anyhow::Result<Value> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        let filter = a.strings("action_types").map(|names| {
            json!(
                names
                    .iter()
                    .filter_map(|n| USER_ACTION_TYPES.iter().find(|(k, _)| k == n).map(|(_, id)| id.to_string()))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        });
        let upstream_limit = if limit < 100 { limit + 1 } else { limit };
        let p = format!(
            "/user_actions.json{}",
            query_string(&[
                ("username", Some(json!(username))),
                ("acting_username", a.get("acting_username").cloned()),
                ("offset", Some(json!(offset))),
                ("limit", Some(json!(upstream_limit))),
                ("filter", filter),
            ])
        );
        let data = with_rate_limit(&format!("discourse-api:{base}"), 200, client.get(&p)).await?;
        let upstream = arr(get(&data, "user_actions"));
        let rows: Vec<Value> = upstream.iter().take(limit as usize).map(|x| project_user_action(x, ctx.max_read())).collect();
        let has_more = if limit < 100 { Some(upstream.len() as i64 > limit) } else { None };
        let returned = rows.len();
        Ok(json!({
            "actions": rows,
            "categories": if is_array(get(&data, "categories")) { data["categories"].clone() } else { json!([]) },
            "meta": {
                "offset": offset, "limit": limit, "returned": returned,
                "has_more": has_more.map(Value::Bool).unwrap_or(Value::Null),
                "next_offset": if has_more == Some(true) { json!(offset + returned as i64) } else { Value::Null },
            }
        }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => upstream_error(&format!("Failed to list actions for {username}"), &e),
    })
}

pub async fn get_chat_messages(ctx: &Ctx, a: &Args) -> R {
    let channel_id = a.i64("channel_id").unwrap_or(0);
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut p = Params::new();
        p.append("page_size", a.i64("page_size").unwrap_or(50).to_string());
        if let Some(t) = a.get("target_message_id") {
            p.append("target_message_id", js_string(t));
        }
        if let Some(d) = a.str("direction").filter(|s| !s.is_empty()) {
            p.append("direction", d);
        }
        if let Some(d) = a.str("target_date").filter(|s| !s.is_empty()) {
            p.append("target_date", d);
        }
        let data = client.get(&format!("/chat/api/channels/{channel_id}/messages?{}", p.encode())).await?;
        let meta = or([get(&data, "meta"), Some(&json!({}))]);
        let limit = ctx.max_read();
        let messages: Vec<Value> = arr(get(&data, "messages"))
            .iter()
            .map(|m| {
                let mut o = Map::new();
                insert_some(&mut o, "id", get(m, "id").cloned());
                o.insert("username".into(), or_else(path(m, &["user", "username"]), Value::Null));
                o.insert("created_at".into(), or_else(get(m, "created_at"), Value::Null));
                o.insert(
                    "message".into(),
                    json!(slice_chars(&js_string(&or([get(m, "message"), get(m, "cooked"), Some(&json!(""))])), limit)),
                );
                o.insert("edited".into(), or_else(get(m, "edited"), json!(false)));
                o.insert("thread_id".into(), or_else(get(m, "thread_id"), Value::Null));
                o.insert("in_reply_to_id".into(), or_else(path(m, &["in_reply_to", "id"]), Value::Null));
                Value::Object(o)
            })
            .collect();
        let returned = messages.len();
        Ok(json!({
            "channel_id": channel_id,
            "messages": messages,
            "meta": {
                "returned": returned,
                "can_load_more_past": coalesce([def(&meta, "can_load_more_past"), Some(&json!(false))]),
                "can_load_more_future": coalesce([def(&meta, "can_load_more_future"), Some(&json!(false))]),
                "target_message_id": or_else(get(&meta, "target_message_id"), Value::Null),
            }
        }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to get chat messages: {}", msg(&e)), None),
    })
}
