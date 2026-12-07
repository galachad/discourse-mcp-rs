//! Shared projections (common/post_projection.ts, side_loads.ts, topic_assignments.ts).

use serde_json::{Map, Value, json};

use crate::js::*;

/// `projectPost`.
pub fn project_post(post: &Value, max_read: usize, include_raw: bool) -> Value {
    let raw_source = coalesce([def(post, "raw")]);
    let excerpt_source = coalesce([def(post, "excerpt"), def(post, "blurb")]);
    let topic = get(post, "topic").cloned().unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert(
        "id".into(),
        coalesce([def(post, "id"), def(post, "post_id")]),
    );
    for k in [
        "topic_id",
        "post_number",
        "post_type",
        "username",
        "user_id",
        "name",
        "created_at",
        "updated_at",
    ] {
        m.insert(k.into(), nul(get(post, k)));
    }
    m.insert("excerpt".into(), bounded(Some(&excerpt_source), max_read));
    for k in ["reply_to_post_number", "reply_count", "like_count"] {
        m.insert(k.into(), nul(get(post, k)));
    }
    m.insert(
        "category_id".into(),
        coalesce([def(post, "category_id"), def(&topic, "category_id")]),
    );
    m.insert(
        "topic_slug".into(),
        coalesce([
            def(post, "topic_slug"),
            def(post, "slug"),
            def(&topic, "slug"),
        ]),
    );
    m.insert(
        "topic_title".into(),
        coalesce([
            def(post, "topic_title"),
            def(post, "title"),
            def(&topic, "title"),
        ]),
    );
    for k in ["staff", "moderator", "admin", "hidden", "deleted_at"] {
        m.insert(k.into(), nul(get(post, k)));
    }
    if include_raw {
        m.insert("raw".into(), bounded(Some(&raw_source), max_read));
        m.insert(
            "truncated".into(),
            json!(!raw_source.is_null() && char_len(&js_string(&raw_source)) > max_read),
        );
    }
    for f in ["accepted_answer", "topic_accepted_answer"] {
        copy_if_present(&mut m, post, f);
    }
    Value::Object(m)
}

/// `projectTopic` from post_projection.ts (search results).
pub fn project_search_topic(t: &Value) -> Value {
    let mut m = Map::new();
    for k in [
        "id",
        "slug",
        "title",
        "category_id",
        "posts_count",
        "reply_count",
        "views",
        "like_count",
        "created_at",
        "last_posted_at",
        "closed",
        "archived",
    ] {
        m.insert(k.into(), coalesce([def(t, k)]));
    }
    m.insert(
        "tags".into(),
        if is_array(get(t, "tags")) {
            t["tags"].clone()
        } else {
            json!([])
        },
    );
    for f in ["has_accepted_answer", "accepted_answers", "solved_count"] {
        copy_if_present(&mut m, t, f);
    }
    Value::Object(m)
}

pub fn project_slim_user(u: &Value) -> Value {
    obj(vec![
        ("id", coalesce([def(u, "id")])),
        ("username", coalesce([def(u, "username")])),
        ("name", coalesce([def(u, "name")])),
        ("avatar_template", coalesce([def(u, "avatar_template")])),
        (
            "primary_group_name",
            coalesce([def(u, "primary_group_name")]),
        ),
    ])
}

fn unique_by_id(items: Vec<Value>) -> Vec<Value> {
    let mut seen: Vec<Value> = Vec::new();
    items
        .into_iter()
        .filter(|item| {
            let key = item.get("id").cloned().unwrap_or(Value::Null);
            if key.is_null() || seen.contains(&key) {
                return false;
            }
            seen.push(key);
            true
        })
        .collect()
}

/// `projectSideLoads` — returns the four side-load keys in order.
pub fn project_side_loads(data: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(
        "users".into(),
        Value::Array(unique_by_id(
            arr(get(data, "users"))
                .iter()
                .map(project_slim_user)
                .collect(),
        )),
    );
    m.insert(
        "categories".into(),
        Value::Array(unique_by_id(
            arr(get(data, "categories"))
                .iter()
                .map(|c| {
                    obj(vec![
                        ("id", coalesce([def(c, "id")])),
                        ("name", coalesce([def(c, "name")])),
                        ("slug", coalesce([def(c, "slug")])),
                    ])
                })
                .collect(),
        )),
    );
    m.insert(
        "groups".into(),
        Value::Array(unique_by_id(
            arr(get(data, "groups"))
                .iter()
                .map(|g| {
                    obj(vec![
                        ("id", coalesce([def(g, "id")])),
                        ("name", coalesce([def(g, "name")])),
                        ("full_name", coalesce([def(g, "full_name")])),
                    ])
                })
                .collect(),
        )),
    );
    m.insert(
        "tags".into(),
        Value::Array(
            arr(get(data, "tags"))
                .iter()
                .map(|t| {
                    if t.is_string() {
                        t.clone()
                    } else {
                        obj(vec![
                            ("id", coalesce([def(t, "id")])),
                            ("name", coalesce([def(t, "name")])),
                        ])
                    }
                })
                .collect(),
        ),
    );
    m
}

/// `projectTopicAssignments`.
pub fn project_topic_assignments(topic: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    if topic.is_object() {
        for k in [
            "assigned_to_user",
            "assigned_to_group",
            "indirectly_assigned_to",
            "assignment_note",
            "assignment_status",
        ] {
            copy_if_present(&mut m, topic, k);
        }
    }
    m
}

/// `projectTopic` from filter_topics.ts (rich topic-list projection).
pub fn project_list_topic(topic: &Value) -> Value {
    let posters: Option<Vec<Value>> = get(topic, "posters").and_then(Value::as_array).map(|ps| {
        ps.iter()
            .map(|p| {
                obj(vec![
                    ("user_id", nul(get(p, "user_id"))),
                    ("username", nul(get(p, "username"))),
                    ("description", nul(get(p, "description"))),
                ])
            })
            .collect()
    });
    let re = regex::Regex::new(r"(?i)most recent poster").unwrap();
    let last_poster = posters
        .as_ref()
        .and_then(|ps| {
            ps.iter().find(|p| {
                p.get("description")
                    .and_then(Value::as_str)
                    .map(|d| re.is_match(d))
                    .unwrap_or(false)
            })
        })
        .cloned()
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("id".into(), nul(get(topic, "id")));
    m.insert("slug".into(), nul(get(topic, "slug")));
    // `optional(topic?.title ?? topic?.fancy_title)`: undefined -> null, explicit null kept.
    m.insert(
        "title".into(),
        coalesce([def(topic, "title"), def(topic, "fancy_title")]),
    );
    m.insert("category_id".into(), nul(get(topic, "category_id")));
    m.insert(
        "tags".into(),
        if is_array(get(topic, "tags")) {
            topic["tags"].clone()
        } else {
            Value::Null
        },
    );
    for k in [
        "created_at",
        "last_posted_at",
        "bumped_at",
        "posts_count",
        "reply_count",
        "views",
        "like_count",
        "posters_count",
        "closed",
        "archived",
        "pinned",
        "visible",
    ] {
        m.insert(k.into(), nul(get(topic, k)));
    }
    m.insert(
        "last_poster_username".into(),
        coalesce([
            def(topic, "last_poster_username"),
            def(&last_poster, "username"),
        ]),
    );
    m.insert(
        "posters".into(),
        posters.map(Value::Array).unwrap_or(Value::Null),
    );
    for (k, v) in project_topic_assignments(topic) {
        m.insert(k, v);
    }
    Value::Object(m)
}
