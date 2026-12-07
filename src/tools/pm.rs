//! Private message tools (tools/builtin/private_messages/*).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::args::Args;
use crate::ctx::Ctx;
use crate::http::{HttpClient, http_error};
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;
type Issues = Vec<(String, String)>;

static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_'+\-\.]*[A-Za-z0-9_+-]@([A-Za-z0-9][A-Za-z0-9\-]*\.)+[A-Za-z]{2,}$")
        .unwrap()
});

fn zod_email(s: &str) -> bool {
    // zod v4 email: no leading dot, no consecutive dots in the local part.
    !s.starts_with('.') && !s.contains("..") && EMAIL_RE.is_match(s)
}

fn unsafe_recipient(s: &str) -> bool {
    s.encode_utf16()
        .any(|c| c == b',' as u16 || c <= 31 || (127..=159).contains(&c))
}

/// zod `recipientValue(label, allowAt)` (+ email pipe), returning the trimmed value.
pub fn recipient(
    label: &str,
    allow_at: bool,
    email: bool,
    v: &str,
    path: &str,
    issues: &mut Issues,
) -> String {
    let t = v.trim().to_string();
    let before = issues.len();
    if t.is_empty() {
        issues.push((path.into(), format!("{label} cannot be blank")));
    }
    if unsafe_recipient(&t) {
        issues.push((
            path.into(),
            format!("{label} cannot contain commas or control characters"),
        ));
    }
    if !allow_at && t.contains('@') {
        issues.push((path.into(), format!("{label} cannot contain @")));
    }
    if email && issues.len() == before && !zod_email(&t) {
        issues.push((path.into(), "Invalid email address".into()));
    }
    t
}

pub fn opt_recipient(
    a: &Args,
    key: &str,
    label: &str,
    allow_at: bool,
    email: bool,
    issues: &mut Issues,
) -> Option<String> {
    a.str(key)
        .map(|v| recipient(label, allow_at, email, v, key, issues))
}

pub fn recipient_list(
    a: &Args,
    key: &str,
    label: &str,
    allow_at: bool,
    email: bool,
    issues: &mut Issues,
) -> Vec<String> {
    a.array(key)
        .map(|items| {
            items
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    recipient(
                        label,
                        allow_at,
                        email,
                        v.as_str().unwrap_or_default(),
                        &format!("{key}[{i}]"),
                        issues,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `optionalAuthorUsernameSchema`: trimmed, min length 1.
pub fn author_username(a: &Args, issues: &mut Issues) -> Option<String> {
    a.str("author_username").map(|v| {
        let t = v.trim().to_string();
        if t.is_empty() {
            issues.push((
                "author_username".into(),
                "Too small: expected string to have >=1 characters".into(),
            ));
        }
        t
    })
}

pub fn acting_headers(author: &Option<String>) -> Vec<(String, String)> {
    match author {
        Some(u) if !u.is_empty() => vec![("Api-Username".into(), u.clone())],
        _ => vec![],
    }
}

fn dedupe(groups: &[&Vec<String>]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for g in groups {
        for v in g.iter() {
            if seen.insert(v.to_lowercase()) {
                out.push(v.clone());
            }
        }
    }
    out
}

pub async fn current_username(client: &HttpClient) -> anyhow::Result<String> {
    let data = client.get("/session/current.json").await?;
    match path(&data, &["current_user", "username"]).and_then(Value::as_str) {
        Some(u) if !u.trim().is_empty() => Ok(u.trim().to_string()),
        _ => anyhow::bail!("Authenticated session did not return a current username"),
    }
}

fn assert_pm(data: &Value) -> anyhow::Result<()> {
    if get(data, "archetype").and_then(Value::as_str) != Some("private_message") {
        anyhow::bail!("Topic is not a private message");
    }
    Ok(())
}

pub fn normalize_user(u: &Value) -> Value {
    let mut m = Map::new();
    insert_some(&mut m, "id", get(u, "id").cloned());
    m.insert("username".into(), or_else(get(u, "username"), json!("")));
    m.insert("name".into(), nul(get(u, "name")));
    Value::Object(m)
}

pub fn normalize_group(g: &Value) -> Value {
    let mut m = Map::new();
    insert_some(&mut m, "id", get(g, "id").cloned());
    m.insert("name".into(), or_else(get(g, "name"), json!("")));
    Value::Object(m)
}

fn normalize_post_result(data: &Value, fallback_topic: Option<i64>) -> Map<String, Value> {
    let post = coal_nn(&[get(data, "post")]).unwrap_or_else(|| data.clone());
    let mut m = Map::new();
    insert_some(&mut m, "id", get(&post, "id").cloned());
    let fb = fallback_topic.map(|t| json!(t));
    insert_some(
        &mut m,
        "topic_id",
        coal(&[get(&post, "topic_id"), get(data, "topic_id"), fb.as_ref()]),
    );
    insert_some(
        &mut m,
        "post_number",
        coal(&[get(&post, "post_number"), get(data, "post_number")]),
    );
    m.insert(
        "slug".into(),
        coal_or(
            &[
                get(&post, "topic_slug"),
                get(data, "topic_slug"),
                get(data, "slug"),
            ],
            Value::Null,
        ),
    );
    m.insert(
        "username".into(),
        coal_or(
            &[get(&post, "username"), get(data, "username")],
            Value::Null,
        ),
    );
    m
}

fn author_applied(author: &Option<String>, normalized: &Map<String, Value>) -> Value {
    match author {
        Some(a) if !a.is_empty() => match normalized.get("username") {
            Some(u) if truthy(u) => json!(js_string(u).to_lowercase() == a.to_lowercase()),
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}

fn opt_str(v: &Option<String>) -> Value {
    v.clone().map(Value::String).unwrap_or(Value::Null)
}

pub async fn list(ctx: &Ctx, a: &Args) -> R {
    let tool = "discourse_list_private_messages";
    let mut issues = Issues::new();
    let username = opt_recipient(a, "username", "Username", false, false, &mut issues);
    let group = opt_recipient(a, "group_name", "Group name", false, false, &mut issues);
    if !issues.is_empty() {
        return Ok(input_error(tool, &issues));
    }
    let mailbox = a.str("mailbox").unwrap_or("inbox").to_string();
    let page = a.i64("page").unwrap_or(0);
    let per_page = a.i64("per_page").unwrap_or(30);
    if group.is_some() && mailbox == "sent" {
        return Ok(validation_error(
            "mailbox",
            "Group private-message mailboxes do not support sent",
        ));
    }
    if let Some(e) = require_authenticated(&ctx.site) {
        return Ok(e);
    }
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let username = match username {
            Some(u) => u,
            None => current_username(&client).await?,
        };
        let user = encode_component(&username);
        let route = match &group {
            Some(g) => {
                let suffix = if mailbox == "inbox" {
                    String::new()
                } else {
                    format!("/{mailbox}")
                };
                format!(
                    "/topics/private-messages-group/{user}/{}{suffix}.json",
                    encode_component(g)
                )
            }
            None => {
                let prefix = if mailbox == "inbox" {
                    "private-messages".to_string()
                } else {
                    format!("private-messages-{mailbox}")
                };
                format!("/topics/{prefix}/{user}.json")
            }
        };
        let data = client
            .get(&format!("{route}?page={page}&per_page={per_page}"))
            .await?;
        let messages: Vec<Value> = arr(path(&data, &["topic_list", "topics"]))
            .iter()
            .map(|t| {
                let participants: Vec<Value> = arr(get(t, "participants"))
                    .iter()
                    .filter_map(|p| get(p, "user"))
                    .filter(|u| truthy(u) && get(u, "username").is_some_and(Value::is_string))
                    .map(normalize_user)
                    .collect();
                let mut m = Map::new();
                insert_some(&mut m, "topic_id", get(t, "id").cloned());
                m.insert(
                    "slug".into(),
                    match get(t, "slug").filter(|s| truthy(s)) {
                        Some(s) => s.clone(),
                        None => json!(
                            coal_nn(&[get(t, "id")])
                                .map(|v| js_string(&v))
                                .unwrap_or_default()
                        ),
                    },
                );
                m.insert("title".into(), or_else(get(t, "title"), json!("")));
                m.insert(
                    "posts_count".into(),
                    coal_or(&[get(t, "posts_count")], json!(0)),
                );
                m.insert(
                    "reply_count".into(),
                    coal_or(&[get(t, "reply_count")], json!(0)),
                );
                for k in [
                    "created_at",
                    "last_posted_at",
                    "bumped_at",
                    "last_read_post_number",
                ] {
                    m.insert(k.into(), nul(get(t, k)));
                }
                m.insert(
                    "unread_posts".into(),
                    coal_or(&[get(t, "unread_posts")], json!(0)),
                );
                m.insert("unseen".into(), coal_or(&[get(t, "unseen")], json!(false)));
                m.insert(
                    "topic_archived".into(),
                    coal_or(&[get(t, "archived")], json!(false)),
                );
                m.insert("message_archived".into(), nul(get(t, "message_archived")));
                m.insert(
                    "notification_level".into(),
                    nul(get(t, "notification_level")),
                );
                m.insert("recent_participants".into(), Value::Array(participants));
                Value::Object(m)
            })
            .collect();
        let has_more = truthy_opt(path(&data, &["topic_list", "more_topics_url"]));
        let mut out = Map::new();
        out.insert("mailbox".into(), json!(mailbox));
        out.insert("username".into(), json!(username));
        out.insert("group_name".into(), opt_str(&group));
        out.insert("messages".into(), Value::Array(messages));
        out.insert(
            "meta".into(),
            json!({ "page": page, "per_page": per_page, "has_more": has_more }),
        );
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        json_error(
            format!("Failed to list private messages: {}", msg(&e)),
            None,
        )
    }))
}

pub async fn read(ctx: &Ctx, a: &Args) -> R {
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let post_limit = a.i64("post_limit").unwrap_or(5).max(0) as usize;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_authenticated(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let start = a.i64("start_post_number").unwrap_or(1);
        let mut current = start;
        let mut posts: Vec<Value> = Vec::new();
        let mut topic = Value::Null;
        let limit = ctx.max_read();
        let pn = |p: &Value| num(get(p, "post_number")).unwrap_or(0.0);
        for i in 0..10 {
            if posts.len() >= post_limit {
                break;
            }
            let p = if current > 1 {
                format!("/t/{topic_id}.json?post_number={current}&include_raw=true")
            } else {
                format!("/t/{topic_id}.json?include_raw=true")
            };
            let data = client.get(&p).await?;
            if i == 0 {
                assert_pm(&data)?;
                topic = data.clone();
            }
            let mut stream: Vec<Value> = arr(path(&data, &["post_stream", "posts"])).to_vec();
            stream.sort_by(|a, b| pn(a).partial_cmp(&pn(b)).unwrap_or(std::cmp::Ordering::Equal));
            let filtered: Vec<Value> = stream.into_iter().filter(|p| pn(p) >= current as f64).collect();
            for post in &filtered {
                if posts.len() >= post_limit {
                    break;
                }
                let raw = coal_nn(&[get(post, "raw"), get(post, "cooked"), get(post, "excerpt")]).map(|v| js_string(&v)).unwrap_or_default();
                let mut m = Map::new();
                insert_some(&mut m, "id", get(post, "id").cloned());
                insert_some(&mut m, "post_number", get(post, "post_number").cloned());
                m.insert("reply_to_post_number".into(), nul(get(post, "reply_to_post_number")));
                m.insert("user_id".into(), nul(get(post, "user_id")));
                m.insert("username".into(), or_else(get(post, "username"), json!("")));
                insert_some(&mut m, "created_at", get(post, "created_at").cloned());
                m.insert("raw".into(), json!(slice_chars(&raw, limit)));
                posts.push(Value::Object(m));
            }
            if filtered.is_empty() {
                break;
            }
            current = filtered.last().map(|p| pn(p) as i64).unwrap_or(current) + 1;
        }
        let returned = posts.len() as i64;
        let users: Vec<Value> = arr(path(&topic, &["details", "allowed_users"])).iter().map(normalize_user).collect();
        let groups: Vec<Value> = arr(path(&topic, &["details", "allowed_groups"])).iter().map(normalize_group).collect();
        let posts_count = coal_or(&[get(&topic, "posts_count")], json!(returned));
        let pc_for_more = num(get(&topic, "posts_count")).unwrap_or(0.0);
        let mut out = Map::new();
        out.insert("topic_id".into(), json!(topic_id));
        out.insert("slug".into(), or_else(get(&topic, "slug"), json!(topic_id.to_string())));
        out.insert("title".into(), or_else(get(&topic, "title"), json!(format!("Private message {topic_id}"))));
        out.insert("archetype".into(), json!("private_message"));
        out.insert("subtype".into(), nul(get(&topic, "subtype")));
        out.insert("posts_count".into(), posts_count);
        out.insert("last_read_post_number".into(), nul(get(&topic, "last_read_post_number")));
        out.insert("topic_archived".into(), coal_or(&[get(&topic, "archived")], json!(false)));
        out.insert("message_archived".into(), coal_or(&[get(&topic, "message_archived")], json!(false)));
        out.insert("allowed_users".into(), Value::Array(users));
        out.insert("allowed_groups".into(), Value::Array(groups));
        out.insert("posts".into(), Value::Array(posts));
        out.insert(
            "meta".into(),
            json!({ "start_post": start, "returned": returned, "has_more": pc_for_more > (start + returned - 1) as f64 }),
        );
        Ok(json_response(Value::Object(out)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        json_error(
            format!("Failed to read private message {topic_id}: {}", msg(&e)),
            None,
        )
    }))
}

pub async fn create(ctx: &Ctx, a: &Args) -> R {
    let tool = "discourse_create_private_message";
    let mut issues = Issues::new();
    let usernames = recipient_list(a, "usernames", "Username", false, false, &mut issues);
    let groups = recipient_list(a, "group_names", "Group name", false, false, &mut issues);
    let emails = recipient_list(
        a,
        "email_addresses",
        "Email address",
        true,
        true,
        &mut issues,
    );
    let author = author_username(a, &mut issues);
    if !issues.is_empty() {
        return Ok(input_error(tool, &issues));
    }
    if usernames.len() + groups.len() + emails.len() == 0 {
        return Ok(validation_error(
            "usernames",
            "At least one private-message recipient is required",
        ));
    }
    let title = a.str("title").unwrap_or_default().to_string();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_acting_user(&ctx.site, author.as_deref()) {
            return Ok(e);
        }
        let recipients = dedupe(&[&usernames, &groups, &emails]);
        rate_limit("post", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let body = json!({
            "title": title,
            "raw": a.str("raw").unwrap_or_default(),
            "archetype": "private_message",
            "target_recipients": recipients.join(","),
        });
        let data = client
            .post_with("/posts.json", body, acting_headers(&author))
            .await?;
        let mut n = normalize_post_result(&data, None);
        let applied = author_applied(&author, &n);
        n.insert(
            "title".into(),
            coal_or(
                &[get(&data, "topic_title"), get(&data, "title")],
                json!(title),
            ),
        );
        n.insert("requested_author".into(), opt_str(&author));
        n.insert("author_applied".into(), applied);
        Ok(json_response(Value::Object(n)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        let details = if groups.is_empty() {
            None
        } else {
            Some(json!({ "group_names": groups }))
        };
        json_error(
            format!("Failed to create private message: {}", msg(&e)),
            details,
        )
    }))
}

pub async fn reply(ctx: &Ctx, a: &Args) -> R {
    let tool = "discourse_reply_private_message";
    let mut issues = Issues::new();
    let author = author_username(a, &mut issues);
    if !issues.is_empty() {
        return Ok(input_error(tool, &issues));
    }
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let reply_to = a.get("reply_to_post_number").cloned();
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_acting_user(&ctx.site, author.as_deref()) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let headers = acting_headers(&author);
        assert_pm(
            &client
                .get_with(
                    &format!("/t/{topic_id}.json?track_visit=false"),
                    headers.clone(),
                )
                .await?,
        )?;
        rate_limit("post", 1000).await;
        let mut payload = Map::new();
        payload.insert("topic_id".into(), json!(topic_id));
        payload.insert("raw".into(), json!(a.str("raw").unwrap_or_default()));
        if let Some(r) = &reply_to {
            payload.insert("reply_to_post_number".into(), r.clone());
        }
        let data = client
            .post_with("/posts.json", Value::Object(payload), headers)
            .await?;
        let mut n = normalize_post_result(&data, Some(topic_id));
        let applied = author_applied(&author, &n);
        n.insert(
            "reply_to_post_number".into(),
            coal(&[
                get(&data, "reply_to_post_number"),
                path(&data, &["post", "reply_to_post_number"]),
                reply_to.as_ref(),
            ])
            .unwrap_or(Value::Null),
        );
        n.insert("requested_author".into(), opt_str(&author));
        n.insert("author_applied".into(), applied);
        Ok(json_response(Value::Object(n)))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        json_error(
            format!("Failed to reply to private message {topic_id}: {}", msg(&e)),
            None,
        )
    }))
}

pub async fn invite(ctx: &Ctx, a: &Args) -> R {
    let tool = "discourse_invite_to_private_message";
    let mut issues = Issues::new();
    let username = opt_recipient(a, "username", "Username", false, false, &mut issues);
    let group = opt_recipient(a, "group_name", "Group name", false, false, &mut issues);
    let email = opt_recipient(a, "email_address", "Email address", true, true, &mut issues);
    let author = author_username(a, &mut issues);
    if !issues.is_empty() {
        return Ok(input_error(tool, &issues));
    }
    let count = [&username, &group, &email]
        .iter()
        .filter(|v| v.is_some())
        .count();
    if count != 1 {
        return Ok(validation_error(
            "(root)",
            "Exactly one of username, group_name, or email_address is required",
        ));
    }
    let group_truthy = group.as_ref().is_some_and(|g| !g.is_empty());
    let email_truthy = email.as_ref().is_some_and(|g| !g.is_empty());
    if a.get("notify_group_members").is_some() && !group_truthy {
        return Ok(validation_error(
            "notify_group_members",
            "notify_group_members is only valid with group_name",
        ));
    }
    if a.get("custom_message").is_some() && !email_truthy {
        return Ok(validation_error(
            "custom_message",
            "custom_message is only valid with email_address",
        ));
    }
    let topic_id = a.i64("topic_id").unwrap_or(0);
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
            return Ok(e);
        }
        if let Some(e) = require_acting_user(&ctx.site, author.as_deref()) {
            return Ok(e);
        }
        rate_limit("post", 1000).await;
        let (_, client) = ctx.site.ensure_selected()?;
        let headers = acting_headers(&author);
        if let Some(g) = group.as_ref().filter(|g| !g.is_empty()) {
            let notify = a.bool("notify_group_members").unwrap_or(true);
            let data = client
                .post_with(
                    &format!("/t/{topic_id}/invite-group.json"),
                    json!({ "group": g, "should_notify": if notify { "true" } else { "false" } }),
                    headers,
                )
                .await?;
            let grp = coal_nn(&[get(&data, "group")]).unwrap_or_else(|| data.clone());
            return Ok(json_response(json!({
                "topic_id": topic_id,
                "recipient_type": "group",
                "status": "added",
                "group": normalize_group(&grp),
                "notifications_requested": notify,
            })));
        }
        let mut payload = Map::new();
        match username.as_ref().filter(|u| !u.is_empty()) {
            Some(u) => {
                payload.insert("user".into(), json!(u));
            }
            None => insert_some(&mut payload, "email", email.clone().map(Value::String)),
        }
        if let Some(c) = a.get("custom_message") {
            payload.insert("custom_message".into(), c.clone());
        }
        let data = client.post_with(&format!("/t/{topic_id}/invite.json"), Value::Object(payload), headers).await?;
        if let Some(u) = get(&data, "user").filter(|u| truthy(u)) {
            return Ok(json_response(json!({
                "topic_id": topic_id, "recipient_type": "user", "status": "added", "user": normalize_user(u),
            })));
        }
        Ok(json_response(json!({
            "topic_id": topic_id, "recipient_type": "email", "status": "submitted",
            "participant_added": false, "outcome_confirmed": false,
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        let hint = match (&group, http_error(&e)) {
            (Some(g), Some(h)) if !g.is_empty() && h.status == 404 => {
                format!(" Use the canonical exact-case group name ({g}).")
            }
            _ => String::new(),
        };
        json_error(
            format!(
                "Failed to invite participant to private message {topic_id}: {}{hint}",
                msg(&e)
            ),
            None,
        )
    }))
}
