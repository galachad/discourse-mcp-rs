//! Drafts and core mutations (drafts.ts, create_*.ts, update_*.ts, upload_file.ts).

use serde_json::{Map, Value, json};

use super::args::Args;
use crate::ctx::Ctx;
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

pub async fn get_draft(ctx: &Ctx, a: &Args) -> R {
    let key = a.str("draft_key").unwrap_or_default().to_string();
    let res: anyhow::Result<Value> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut p = Params::new();
        if let Some(s) = a.i64("sequence") {
            p.set("sequence", s.to_string());
        }
        let q = p.encode();
        let url = format!("/drafts/{}.json{}", encode_component(&key), if q.is_empty() { String::new() } else { format!("?{q}") });
        let data = client.get(&url).await?;
        let Some(draft) = get(&data, "draft").filter(|d| truthy(d)) else {
            return Ok(json!({ "draft_key": key, "found": false }));
        };
        let ds = js_string(draft);
        let parsed: Value = serde_json::from_str(&ds).unwrap_or_else(|_| json!({ "raw": ds }));
        Ok(json!({
            "draft_key": key,
            "sequence": coalesce([def(&data, "draft_sequence")]),
            "found": true,
            "data": {
                "title": or_else(get(&parsed, "title"), Value::Null),
                "reply": or_else(get(&parsed, "reply"), Value::Null),
                "category_id": or_else(get(&parsed, "categoryId"), Value::Null),
                "tags": if is_array(get(&parsed, "tags")) { parsed["tags"].clone() } else { json!([]) },
                "action": or_else(get(&parsed, "action"), Value::Null),
            }
        }))
    }
    .await;
    Ok(match res {
        Ok(v) => json_response(v),
        Err(e) => json_error(format!("Failed to get draft: {}", msg(&e)), None),
    })
}

pub async fn save_draft(ctx: &Ctx, a: &Args) -> R {
    let key = a.str("draft_key").unwrap_or_default().to_string();
    let sequence = a.i64("sequence").unwrap_or(0);
    if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
        return Ok(e);
    }
    rate_limit("draft", 500).await;
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let mut d = Map::new();
        d.insert("reply".into(), json!(a.str("reply").unwrap_or_default()));
        let action = a.string("action").or_else(|| {
            if key == "new_topic" {
                Some("createTopic".into())
            } else if key == "new_private_message" {
                Some("privateMessage".into())
            } else if key.starts_with("topic_") {
                Some("reply".into())
            } else {
                None
            }
        });
        if let Some(act) = action {
            d.insert("action".into(), json!(act));
        }
        if let Some(t) = a.str("title").filter(|s| !s.is_empty()) {
            d.insert("title".into(), json!(t));
        }
        if let Some(c) = a.get("category_id") {
            d.insert("categoryId".into(), c.clone());
        }
        if let Some(tags) = a.array("tags").filter(|t| !t.is_empty()) {
            d.insert("tags".into(), Value::Array(tags.clone()));
        }
        if let Some(rest) = key.strip_prefix("topic_") {
            let digits: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '+').collect();
            if let Ok(id) = digits.parse::<i64>() {
                d.insert("topic_id".into(), json!(id));
            }
        }
        let payload = json!({ "draft_key": key, "data": json_text(&Value::Object(d)), "sequence": sequence });
        let result = client.post("/drafts.json", payload).await?;
        if let Some(cu) = get(&result, "conflict_user").filter(|c| truthy(c)) {
            return Ok(json_error(
                "Draft conflict detected",
                Some(json!({ "conflict_user_id": nul(get(cu, "id")), "new_sequence": coalesce([def(&result, "draft_sequence"), Some(&json!(sequence))]) })),
            ));
        }
        Ok(json_response(json!({
            "draft_key": key,
            "sequence": coalesce([def(&result, "draft_sequence"), Some(&json!(sequence))]),
            "saved": true,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| json_error(format!("Failed to save draft: {}", msg(&e)), None)))
}

pub async fn delete_draft(ctx: &Ctx, a: &Args) -> R {
    let key = a.str("draft_key").unwrap_or_default().to_string();
    let sequence = a.i64("sequence").unwrap_or(0);
    if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
        return Ok(e);
    }
    rate_limit("draft", 500).await;
    let res: anyhow::Result<()> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        client
            .delete(
                &format!("/drafts/{}.json", encode_component(&key)),
                Some(json!({ "sequence": sequence })),
            )
            .await?;
        Ok(())
    }
    .await;
    Ok(match res {
        Ok(()) => json_response(json!({ "draft_key": key, "deleted": true })),
        Err(e) => {
            let m = msg(&e);
            let l = m.to_lowercase();
            if m.contains("409") || l.contains("conflict") || l.contains("sequence") {
                json_error(
                    "Sequence mismatch - draft may have been modified",
                    Some(json!({ "draft_key": key })),
                )
            } else {
                json_error(format!("Failed to delete draft: {m}"), None)
            }
        }
    })
}

fn author_applied(requested: &Option<String>, actual: &Value) -> Value {
    match requested {
        Some(r) => match actual.as_str() {
            Some(a) => json!(a.to_lowercase() == r.to_lowercase()),
            None if truthy(actual) => json!(js_string(actual).to_lowercase() == r.to_lowercase()),
            None => Value::Null,
        },
        None => Value::Null,
    }
}

pub async fn create_post(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let author = a.string("author_username");
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_acting_user(&ctx.site, author.as_deref()) {
            return Ok(e);
        }
        rate_limit("post", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut headers = Vec::new();
        if let Some(u) = author.as_ref().filter(|u| !u.is_empty()) {
            headers.push(("Api-Username".to_string(), u.clone()));
        }
        let data = client
            .post_with(
                "/posts.json",
                json!({ "topic_id": topic_id, "raw": a.str("raw").unwrap_or_default() }),
                headers,
            )
            .await?;
        let actual = coalesce([
            def(&data, "username"),
            path(&data, &["post", "username"]).filter(|v| !v.is_null()),
        ]);
        let requested = author.clone().filter(|s| !s.is_empty());
        let mut m = Map::new();
        insert_some(
            &mut m,
            "id",
            or_opt(&[get(&data, "id"), path(&data, &["post", "id"])]),
        );
        m.insert(
            "topic_id".into(),
            or_else(get(&data, "topic_id"), json!(topic_id)),
        );
        insert_some(
            &mut m,
            "post_number",
            or_opt(&[
                get(&data, "post_number"),
                path(&data, &["post", "post_number"]),
            ]),
        );
        m.insert("username".into(), actual.clone());
        m.insert(
            "requested_author".into(),
            requested.clone().map(Value::String).unwrap_or(Value::Null),
        );
        m.insert("author_applied".into(), author_applied(&requested, &actual));
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_error("Failed to create post", &e)))
}

pub async fn create_topic(ctx: &Ctx, a: &Args) -> R {
    let title = a.str("title").unwrap_or_default().to_string();
    let author = a.string("author_username");
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_acting_user(&ctx.site, author.as_deref()) {
            return Ok(e);
        }
        rate_limit("topic", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut payload = Map::new();
        payload.insert("title".into(), json!(title));
        payload.insert("raw".into(), json!(a.str("raw").unwrap_or_default()));
        if let Some(c) = a.get("category_id") {
            payload.insert("category".into(), c.clone());
        }
        if let Some(t) = a.array("tags").filter(|t| !t.is_empty()) {
            payload.insert("tags".into(), Value::Array(t.clone()));
        }
        let mut headers = Vec::new();
        if let Some(u) = author.as_ref().filter(|u| !u.is_empty()) {
            headers.push(("Api-Username".to_string(), u.clone()));
        }
        let data = client
            .post_with("/posts.json", Value::Object(payload), headers)
            .await?;
        let actual = coalesce([
            def(&data, "username"),
            path(&data, &["post", "username"]).filter(|v| !v.is_null()),
        ]);
        let requested = author.clone().filter(|s| !s.is_empty());
        let mut m = Map::new();
        insert_some(
            &mut m,
            "id",
            or_opt(&[get(&data, "id"), path(&data, &["post", "id"])]),
        );
        insert_some(
            &mut m,
            "topic_id",
            or_opt(&[
                get(&data, "topic_id"),
                get(&data, "topicId"),
                path(&data, &["topic", "id"]),
            ]),
        );
        m.insert(
            "slug".into(),
            or([
                get(&data, "topic_slug"),
                path(&data, &["topic", "slug"]),
                Some(&Value::Null),
            ]),
        );
        m.insert(
            "title".into(),
            or([
                get(&data, "topic_title"),
                get(&data, "title"),
                Some(&json!(title)),
            ]),
        );
        m.insert("username".into(), actual.clone());
        m.insert(
            "requested_author".into(),
            requested.clone().map(Value::String).unwrap_or(Value::Null),
        );
        m.insert("author_applied".into(), author_applied(&requested, &actual));
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_error("Failed to create topic", &e)))
}

pub async fn create_category(ctx: &Ctx, a: &Args) -> R {
    let name = a.str("name").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("category", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut p = Map::new();
        p.insert("name".into(), json!(name));
        for k in [
            "color",
            "text_color",
            "parent_category_id",
            "description",
            "emoji",
            "icon",
        ] {
            if let Some(v) = a.get(k).filter(|v| truthy(v)) {
                p.insert(k.into(), v.clone());
            }
        }
        if a.get("emoji").map(truthy).unwrap_or(false) {
            p.insert("style_type".into(), json!(2));
        } else if a.get("icon").map(truthy).unwrap_or(false) {
            p.insert("style_type".into(), json!(1));
        }
        let data = client.post("/categories.json", Value::Object(p)).await?;
        let cat = or([get(&data, "category"), Some(&data)]);
        let mut m = Map::new();
        insert_some(&mut m, "id", get(&cat, "id").cloned());
        let slug = match get(&cat, "slug").filter(|s| truthy(s)) {
            Some(s) => s.clone(),
            None => match get(&cat, "name").filter(|s| truthy(s)) {
                Some(n) => {
                    let re = regex::Regex::new(r"\s+").unwrap();
                    json!(re.replace_all(&js_string(n).to_lowercase(), "-"))
                }
                None => Value::Null,
            },
        };
        m.insert("slug".into(), slug);
        m.insert("name".into(), or_else(get(&cat, "name"), json!(name)));
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| json_error(format!("Failed to create category: {}", msg(&e)), None)))
}

pub async fn create_user(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_global_api_key(&ctx.site, "User creation") {
            return Ok(e);
        }
        rate_limit("user", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let username = a.str("username").unwrap_or_default().to_string();
        let body = json!({
            "username": username,
            "email": a.str("email").unwrap_or_default(),
            "name": a.str("name").unwrap_or_default(),
            "password": a.str("password").unwrap_or_default(),
            "active": a.bool("active").unwrap_or(true),
            "approved": a.bool("approved").unwrap_or(true),
        });
        let response = client.post("/users.json", body).await?;
        if truthy_opt(get(&response, "success")) {
            let user_id = get(&response, "user_id").filter(|v| v.is_number()).cloned();
            let confirmed = user_id.is_some();
            let created_username = if confirmed { Some(js_string(&or_else(get(&response, "username"), json!(username)))) } else { None };
            let mut avatar_updated = false;
            let mut avatar_error: Option<String> = None;
            let upload_id = a.get("upload_id").cloned();
            if let (Some(uid), true, Some(cu)) = (&upload_id, confirmed, created_username.as_ref().filter(|s| !s.is_empty())) {
                rate_limit("user", 1000).await;
                match client
                    .put_with(
                        &format!("/u/{}/preferences/avatar/pick.json", encode_component(cu)),
                        json!({ "upload_id": uid, "type": "uploaded" }),
                        vec![("Api-Username".into(), cu.clone())],
                    )
                    .await
                {
                    Ok(_) => avatar_updated = true,
                    Err(e) => {
                        let m = msg(&e);
                        ctx.logger.error(&format!("Failed to set avatar for new user {cu}: {m}"));
                        avatar_error = Some(m);
                    }
                }
            } else if upload_id.is_some() && !confirmed {
                avatar_error = Some("Avatar assignment skipped because Discourse did not confirm account creation".into());
            }
            let mut m = Map::new();
            m.insert("request_accepted".into(), json!(true));
            m.insert("created".into(), if confirmed { json!(true) } else { Value::Null });
            m.insert("user_id".into(), user_id.unwrap_or(Value::Null));
            m.insert("username".into(), created_username.map(Value::String).unwrap_or(Value::Null));
            m.insert("requested_username".into(), json!(username));
            m.insert("name".into(), json!(a.str("name").unwrap_or_default()));
            m.insert("email".into(), json!(a.str("email").unwrap_or_default()));
            m.insert("active".into(), coalesce([def(&response, "active")]));
            m.insert("avatar_updated".into(), json!(avatar_updated));
            m.insert("message".into(), or_else(get(&response, "message"), json!("Account request accepted")));
            if !confirmed {
                m.insert(
                    "warning".into(),
                    json!("Discourse did not return user_id, so account creation is unconfirmed and may be an anti-enumeration response."),
                );
            }
            if let Some(ae) = avatar_error.filter(|s| !s.is_empty()) {
                m.insert("avatar_error".into(), json!(ae));
            }
            Ok(json_response(Value::Object(m)))
        } else {
            let mut d = Map::new();
            if let Some(e) = get(&response, "errors").filter(|v| truthy(v)) {
                d.insert("errors".into(), e.clone());
            }
            if let Some(v) = get(&response, "values").filter(|v| truthy(v)) {
                d.insert("values".into(), v.clone());
            }
            let m = js_string(&or_else(get(&response, "message"), json!("Unknown error")));
            Ok(json_error(m, if d.is_empty() { None } else { Some(Value::Object(d)) }))
        }
    }
    .await;
    Ok(res.unwrap_or_else(|e| mutation_error("Failed to create user", &e)))
}

/// Shared error mapping for update_post / update_topic.
fn update_error(kind: &str, e: &anyhow::Error, conflict_409: bool) -> Out {
    let (status, body) = match http_error(e) {
        Some(h) => (Some(h.status), Some(h.body.clone()).filter(truthy)),
        None => (None, None),
    };
    if status == Some(403) {
        return json_error(
            format!("Permission denied: cannot update this {kind}"),
            Some(json!({ "status": 403 })),
        );
    }
    if conflict_409 && status == Some(409) {
        return json_error(
            "Conflict: topic was modified since last read",
            Some(
                json!({ "hint": "Re-read the topic to get current state before updating", "status": 409 }),
            ),
        );
    }
    if status == Some(422) {
        let errors = body
            .as_ref()
            .and_then(|b| get(b, "errors"))
            .filter(|v| truthy(v))
            .cloned()
            .unwrap_or_else(|| json!(msg(e)));
        let text = match &errors {
            Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(", "),
            other => js_string(other),
        };
        let mut d = Map::new();
        d.insert("status".into(), json!(422));
        insert_some(&mut d, "body", body);
        return json_error(format!("Validation failed: {text}"), Some(Value::Object(d)));
    }
    let mut d = Map::new();
    insert_some(&mut d, "status", status.map(|s| json!(s)));
    insert_some(&mut d, "body", body);
    json_error(
        format!("Failed to update {kind}: {}", msg(e)),
        if d.is_empty() {
            None
        } else {
            Some(Value::Object(d))
        },
    )
}

pub async fn update_post(ctx: &Ctx, a: &Args) -> R {
    let post_id = a.i64("post_id").unwrap_or(0);
    let raw = a.str("raw").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("post", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut post = Map::new();
        post.insert("raw".into(), json!(raw));
        if let Some(r) = a.raw("edit_reason") {
            post.insert("edit_reason".into(), r.clone());
        }
        let data = client
            .put(
                &format!("/posts/{}.json", encode_component(&post_id.to_string())),
                json!({ "post": post }),
            )
            .await?;
        let p = or([get(&data, "post"), Some(&data)]);
        Ok(json_response(json!({
            "id": coalesce([def(&p, "id"), Some(&json!(post_id))]),
            "topic_id": coalesce([def(&p, "topic_id")]),
            "post_number": coalesce([def(&p, "post_number")]),
            "raw": coalesce([def(&p, "raw"), Some(&json!(raw))]),
            "updated_at": coalesce([def(&p, "updated_at")]),
            "edit_reason": coalesce([def(&p, "edit_reason"), a.get("edit_reason")]),
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| update_error("post", &e, false)))
}

pub async fn update_topic(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if !a.has("title") && !a.has("category_id") && !a.has("tags") && !a.has("featured_link") {
            return Ok(json_error("At least one of title, category_id, tags, or featured_link is required", None));
        }
        rate_limit("topic", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        if a.has("original_title") || a.has("original_tags") {
            let cur = client.get(&format!("/t/{}.json", encode_component(&topic_id.to_string()))).await?;
            if let Some(ot) = a.get("original_title") {
                if get(&cur, "title") != Some(ot) {
                    let mut d = Map::new();
                    d.insert("hint".into(), json!("Re-read the topic to get current state before updating"));
                    d.insert("expected_title".into(), ot.clone());
                    insert_some(&mut d, "actual_title", get(&cur, "title").cloned());
                    return Ok(json_error("Conflict: topic was modified since last read", Some(Value::Object(d))));
                }
            }
            if let Some(otags) = a.array("original_tags") {
                let mut current: Vec<Value> = arr(get(&cur, "tags")).to_vec();
                current.sort_by_key(js_string);
                let mut expected = otags.clone();
                expected.sort_by_key(js_string);
                if json_text(&Value::Array(current)) != json_text(&Value::Array(expected)) {
                    return Ok(json_error(
                        "Conflict: topic was modified since last read",
                        Some(json!({
                            "hint": "Re-read the topic to get current state before updating",
                            "expected_tags": otags,
                            "actual_tags": or([get(&cur, "tags"), Some(&json!([]))]),
                        })),
                    ));
                }
            }
        }
        let mut payload = Map::new();
        let mut fields = Vec::new();
        for k in ["title", "category_id", "tags", "featured_link"] {
            if let Some(v) = a.raw(k) {
                payload.insert(k.into(), v.clone());
                fields.push(k);
            }
        }
        let data = client.put(&format!("/t/-/{}.json", encode_component(&topic_id.to_string())), Value::Object(payload)).await?;
        let t = or([get(&data, "basic_topic"), Some(&data)]);
        let mut topic = Map::new();
        topic.insert("id".into(), coalesce([def(&t, "id"), Some(&json!(topic_id))]));
        insert_some(&mut topic, "title", coal(&[get(&t, "title"), a.raw("title")]));
        topic.insert("slug".into(), coalesce([def(&t, "slug")]));
        topic.insert("category_id".into(), coalesce([def(&t, "category_id"), a.get("category_id")]));
        topic.insert(
            "tags".into(),
            if is_array(get(&t, "tags")) { t["tags"].clone() } else { coalesce([a.get("tags"), Some(&json!([]))]) },
        );
        topic.insert("featured_link".into(), coalesce([def(&t, "featured_link"), a.get("featured_link")]));
        Ok(json_response(json!({ "success": true, "topic_id": topic_id, "updated_fields": fields, "topic": topic })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| update_error("topic", &e, true)))
}

pub async fn update_user(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        rate_limit("user", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut payload = Map::new();
        let mut fields: Vec<String> = Vec::new();
        for k in [
            "name",
            "bio_raw",
            "location",
            "website",
            "title",
            "date_of_birth",
            "locale",
            "profile_background_upload_url",
            "card_background_upload_url",
        ] {
            if let Some(v) = a.raw(k) {
                payload.insert(k.into(), v.clone());
                fields.push(k.into());
            }
        }
        let upload_id = a.get("upload_id").cloned();
        if payload.is_empty() && upload_id.is_none() {
            return Ok(json_error(
                "At least one field or upload_id is required",
                None,
            ));
        }
        let enc = encode_component(&username);
        let mut user_response = Value::Null;
        if !payload.is_empty() {
            user_response = client
                .put(&format!("/u/{enc}.json"), Value::Object(payload))
                .await?;
        }
        let mut avatar_updated = false;
        let mut avatar_error = None;
        if let Some(uid) = upload_id {
            rate_limit("user", 1000).await;
            match client
                .put(
                    &format!("/u/{enc}/preferences/avatar/pick.json"),
                    json!({ "upload_id": uid, "type": "uploaded" }),
                )
                .await
            {
                Ok(_) => {
                    avatar_updated = true;
                    fields.push("avatar".into());
                }
                Err(e) => {
                    let m = msg(&e);
                    ctx.logger
                        .error(&format!("Failed to set avatar for user {username}: {m}"));
                    avatar_error = Some(m);
                }
            }
        }
        if !truthy_opt(get(&user_response, "user")) {
            user_response = client.get(&format!("/u/{enc}.json")).await?;
        }
        let user = or([get(&user_response, "user"), Some(&json!({}))]);
        let mut u = Map::new();
        insert_some(&mut u, "id", get(&user, "id").cloned());
        insert_some(&mut u, "username", get(&user, "username").cloned());
        for k in ["name", "bio_raw", "location", "website", "title"] {
            u.insert(k.into(), or_else(get(&user, k), Value::Null));
        }
        u.insert(
            "trust_level".into(),
            coalesce([def(&user, "trust_level"), Some(&json!(0))]),
        );
        u.insert(
            "admin".into(),
            coalesce([def(&user, "admin"), Some(&json!(false))]),
        );
        u.insert(
            "moderator".into(),
            coalesce([def(&user, "moderator"), Some(&json!(false))]),
        );
        let mut m = Map::new();
        m.insert("success".into(), json!(true));
        m.insert("username".into(), json!(username));
        m.insert("updated_fields".into(), json!(fields));
        m.insert("avatar_updated".into(), json!(avatar_updated));
        m.insert("user".into(), Value::Object(u));
        if let Some(ae) = avatar_error.filter(|s: &String| !s.is_empty()) {
            m.insert("avatar_error".into(), json!(ae));
        }
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        let mut d = Map::new();
        if let Some(h) = http_error(&e) {
            if truthy(&h.body) {
                d.insert("body".into(), h.body.clone());
            }
            d.insert("status".into(), json!(h.status));
        }
        json_error(
            format!("Failed to update user: {}", msg(&e)),
            if d.is_empty() {
                None
            } else {
                Some(Value::Object(d))
            },
        )
    }))
}

fn infer_mime(filename: &str, data_uri: Option<&str>) -> String {
    if let Some(m) = data_uri.filter(|s| !s.is_empty()) {
        return m.to_string();
    }
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
    .to_string()
}

const MAX_UPLOAD: usize = 25 * 1024 * 1024;

pub async fn upload_file(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        let upload_type = a.str("upload_type").unwrap_or_default().to_string();
        let image_data = a.str("image_data").filter(|s| !s.is_empty());
        let url_arg = a.str("url").filter(|s| !s.is_empty());
        let filename = a.str("filename").filter(|s| !s.is_empty());
        if image_data.is_some() == url_arg.is_some() {
            return Ok(json_error(
                "Must provide either image_data OR url, not both or neither",
                None,
            ));
        }
        if image_data.is_some() && filename.is_none() {
            return Ok(json_error(
                "filename is required when using image_data",
                None,
            ));
        }
        if ["avatar", "profile_background", "card_background"].contains(&upload_type.as_str())
            && !a.has("user_id")
        {
            return Ok(json_error(
                format!("user_id is required for {upload_type} uploads"),
                None,
            ));
        }
        let mut local: Option<String> = None;
        if let Some(u) = url_arg {
            match url::Url::parse(u) {
                Ok(parsed) => {
                    let scheme = parsed.scheme().to_lowercase();
                    if scheme == "http" || scheme == "https" {
                    } else if scheme == "file" {
                        match parsed.to_file_path() {
                            Ok(p) => local = Some(p.to_string_lossy().to_string()),
                            Err(_) => {
                                return Ok(json_error(
                                    "Invalid file URL: File URL path must be absolute",
                                    None,
                                ));
                            }
                        }
                    } else {
                        return Ok(json_error(
                            format!("Unsupported URL scheme: {scheme}. Use http(s) or file://"),
                            None,
                        ));
                    }
                }
                Err(_) => {
                    if !std::path::Path::new(u).is_absolute() {
                        return Ok(json_error("Local file path must be absolute", None));
                    }
                    local = Some(u.to_string());
                }
            }
            if let Some(l) = &local {
                match crate::safe_file::read_allowed_local_file(
                    l,
                    ctx.opts.allowed_upload_paths.as_deref(),
                    MAX_UPLOAD as u64,
                ) {
                    Ok(f) => local = Some(f.path.to_string_lossy().to_string()),
                    Err(e) => return Ok(json_error(msg(&e), None)),
                }
            }
        }
        rate_limit("upload", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let mut form = reqwest::multipart::Form::new().text("type", upload_type.clone());
        if let Some(uid) = a.get("user_id") {
            form = form.text("user_id", js_string(uid));
        }
        if let (Some(u), None) = (url_arg, &local) {
            form = form.text("url", u.to_string());
        } else if let Some(l) = &local {
            let f = crate::safe_file::read_allowed_local_file(
                l,
                ctx.opts.allowed_upload_paths.as_deref(),
                MAX_UPLOAD as u64,
            )?;
            let name = filename.map(str::to_string).unwrap_or_else(|| {
                std::path::Path::new(l)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            let part = reqwest::multipart::Part::bytes(f.data)
                .file_name(name.clone())
                .mime_str(&infer_mime(&name, None))?;
            form = form.part("file", part);
        } else if let (Some(data), Some(name)) = (image_data, filename) {
            let re = regex::Regex::new(r"(?s)^data:([^;]+);base64,(.+)$").unwrap();
            let (mime, b64) = match re.captures(data) {
                Some(c) => (Some(c[1].to_string()), c[2].to_string()),
                None => (None, data.to_string()),
            };
            let bytes = crate::safe_file::decode_base64(&b64, MAX_UPLOAD)?;
            let part = reqwest::multipart::Part::bytes(bytes)
                .file_name(name.to_string())
                .mime_str(&infer_mime(name, mime.as_deref()))?;
            form = form.part("file", part);
        }
        let r = client.post_multipart("/uploads.json", form, None).await?;
        let mut m = Map::new();
        for k in [
            "id",
            "url",
            "short_url",
            "short_path",
            "original_filename",
            "extension",
            "width",
            "height",
            "filesize",
            "human_filesize",
        ] {
            insert_some(&mut m, k, get(&r, k).cloned());
        }
        Ok(json_response(Value::Object(m)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| json_error(format!("Failed to upload file: {}", msg(&e)), None)))
}
