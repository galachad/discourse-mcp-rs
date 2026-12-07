//! Bounded category/group directory traversal (site/directories.ts) and the
//! lean category/group/tag/chat/draft transforms from util/json_response.ts.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::http::{HttpClient, http_error};
use crate::js::*;
use crate::resp::with_rate_limit;

const CATEGORY_PAGE_SIZE: i64 = 25;
const DEFAULT_MAX_PAGES: i64 = 40;
const DEFAULT_DEADLINE_MS: i64 = 15_000;
const DEFAULT_CACHE_TTL_MS: i64 = 30_000;
const DEFAULT_REQUEST_INTERVAL_MS: i64 = 50;

/// `transformCategory`.
pub fn transform_category(raw: &Value) -> Result<Value, String> {
    let id_ok = is_integer(get(raw, "id")) && num(get(raw, "id")).unwrap_or(0.0) > 0.0;
    let name_ok = get(raw, "name")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let slug_ok = get(raw, "slug")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !id_ok || !name_ok || !slug_ok {
        return Err(
            "Malformed category: expected positive integer id and nonempty name/slug".into(),
        );
    }
    let parent = if is_integer(get(raw, "parent_category_id")) {
        raw["parent_category_id"].clone()
    } else {
        Value::Null
    };
    let mut m = Map::new();
    m.insert("id".into(), raw["id"].clone());
    m.insert("name".into(), raw["name"].clone());
    m.insert("slug".into(), raw["slug"].clone());
    m.insert("pid".into(), parent.clone());
    m.insert("parent_category_id".into(), parent);
    m.insert(
        "read_restricted".into(),
        coalesce([def(raw, "read_restricted"), Some(&json!(false))]),
    );
    m.insert(
        "topic_count".into(),
        coalesce([def(raw, "topic_count"), Some(&json!(0))]),
    );
    m.insert(
        "post_count".into(),
        coalesce([def(raw, "post_count"), Some(&json!(0))]),
    );
    let gps = arr(get(raw, "group_permissions"));
    if !gps.is_empty() {
        let perms: Vec<Value> = gps
            .iter()
            .map(|gp| {
                json!({
                    "gid": coalesce([def(gp, "group_id"), def(gp, "gid"), Some(&json!(0))]),
                    "perm": coalesce([def(gp, "permission_type"), def(gp, "perm"), Some(&json!(1))]),
                })
            })
            .collect();
        m.insert("perms".into(), Value::Array(perms));
    }
    Ok(Value::Object(m))
}

pub fn transform_group(raw: &Value) -> Value {
    let d = |k: &str, f: Value| coalesce([def(raw, k), Some(&f)]);
    json!({
        "id": nul(get(raw, "id")),
        "name": nul(get(raw, "name")),
        "automatic": d("automatic", json!(false)),
        "user_count": d("user_count", Value::Null),
        "vis": d("visibility_level", json!(0)),
        "members_vis": d("members_visibility_level", json!(0)),
        "mention": d("mentionable_level", json!(0)),
        "msg": d("messageable_level", json!(0)),
        "public_admission": d("public_admission", json!(false)),
        "public_exit": d("public_exit", json!(false)),
        "allow_membership_requests": d("allow_membership_requests", json!(false)),
    })
}

pub fn transform_tag(raw: &Value) -> Value {
    json!({
        "id": coalesce([def(raw, "id"), Some(&json!(0))]),
        "name": coalesce([def(raw, "name"), def(raw, "text"), Some(&json!(js_string(&nul(get(raw, "id")))))]),
        "count": coalesce([def(raw, "count"), def(raw, "topic_count"), Some(&json!(0))]),
    })
}

pub fn transform_chat_channel(raw: &Value) -> Value {
    let id = nul(get(raw, "id"));
    json!({
        "id": id,
        "title": or_else(get(raw, "title"), json!(format!("Channel {}", js_string(&id)))),
        "slug": or_else(get(raw, "slug"), json!(js_string(&id))),
        "status": or_else(get(raw, "status"), json!("open")),
        "members_count": coalesce([def(raw, "memberships_count"), def(raw, "members_count"), Some(&json!(0))]),
        "description": or_else(get(raw, "description"), Value::Null),
    })
}

pub fn transform_user_chat_channel(raw: &Value, tracking: &Value) -> Value {
    let id = nul(get(raw, "id"));
    let key = js_string(&id);
    let ct = path(tracking, &["channel_tracking", &key])
        .filter(|v| truthy(v))
        .cloned()
        .unwrap_or(json!({}));
    json!({
        "id": id,
        "title": or_else(get(raw, "title"), json!(format!("Channel {key}"))),
        "slug": or_else(get(raw, "slug"), Value::Null),
        "status": or_else(get(raw, "status"), json!("open")),
        "unread_count": coalesce([def(&ct, "unread_count"), Some(&json!(0))]),
        "mention_count": coalesce([def(&ct, "mention_count"), Some(&json!(0))]),
    })
}

pub fn transform_draft(raw: &Value) -> Value {
    let mut preview = Value::Null;
    if let Some(d) = get(raw, "data").filter(|d| truthy(d)) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&js_string(d)) {
            if let Some(r) = get(&parsed, "reply").filter(|r| truthy(r)) {
                let s = js_string(r);
                preview = json!(if char_len(&s) > 200 {
                    format!("{}...", slice_chars(&s, 200))
                } else {
                    s
                });
            }
        }
    }
    json!({
        "draft_key": nul(get(raw, "draft_key")),
        "sequence": coalesce([def(raw, "sequence"), Some(&json!(0))]),
        "title": or_else(get(raw, "title"), Value::Null),
        "category_id": or_else(get(raw, "category_id"), Value::Null),
        "created_at": or_else(get(raw, "created_at"), Value::Null),
        "reply_preview": preview,
    })
}

#[derive(Clone, Default, Debug)]
pub struct TraversalOptions {
    pub deadline_ms: Option<i64>,
    pub max_pages: Option<i64>,
    pub max_requests: Option<i64>,
    pub max_results: Option<i64>,
    pub cache_ttl_ms: Option<i64>,
    pub request_interval_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct CategoryDirectory {
    pub categories: Vec<Value>,
    pub meta: Value,
}

#[derive(Clone, Debug)]
pub struct GroupDirectory {
    pub groups: Vec<Value>,
    pub meta: Value,
    pub extras: Option<Value>,
    pub total_rows_groups: Option<i64>,
    pub load_more_groups: Option<Value>,
}

fn bounded_int(v: Option<i64>, fallback: i64, min: i64, max: i64) -> i64 {
    v.map(|x| x.clamp(min, max)).unwrap_or(fallback)
}

fn incomplete(
    total: usize,
    reported: Option<i64>,
    pages: i64,
    reason: &str,
    error: Option<String>,
) -> Value {
    let mut m = Map::new();
    m.insert("total".into(), json!(total));
    m.insert(
        "reported_total".into(),
        reported.map(|r| json!(r)).unwrap_or(Value::Null),
    );
    m.insert("pages_fetched".into(), json!(pages));
    m.insert("complete".into(), json!(false));
    m.insert("has_more".into(), json!(true));
    m.insert("truncated_reason".into(), json!(reason));
    if let Some(e) = error {
        m.insert("error".into(), json!(slice_chars(&e, 300)));
    }
    Value::Object(m)
}

fn complete_meta(total: usize, reported: Option<i64>, pages: i64) -> Value {
    json!({ "total": total, "reported_total": reported, "pages_fetched": pages, "complete": true, "has_more": false })
}

fn fallback_allowed(e: &anyhow::Error) -> bool {
    http_error(e)
        .map(|h| [401, 403, 404, 405].contains(&h.status))
        .unwrap_or(false)
}

fn parse_reported_total(v: Option<&Value>) -> Option<i64> {
    if is_integer(v) {
        i64v(v).filter(|n| *n >= 0)
    } else {
        None
    }
}

fn flatten(records: &[Value]) -> Vec<Value> {
    fn visit(raw: &Value, out: &mut Vec<Value>) {
        out.push(raw.clone());
        for c in arr(get(raw, "subcategory_list")) {
            visit(c, out);
        }
    }
    let mut out = Vec::new();
    for r in records {
        visit(r, &mut out);
    }
    out
}

fn category_page(body: &Value) -> (Vec<Value>, Option<i64>, bool) {
    let coll = if is_array(get(body, "categories")) {
        Some(body["categories"].as_array().unwrap().clone())
    } else {
        path(body, &["category_list", "categories"])
            .and_then(Value::as_array)
            .cloned()
    };
    let reported = parse_reported_total(
        coal(&[
            get(body, "categories_count"),
            path(body, &["category_list", "categories_count"]),
        ])
        .as_ref(),
    );
    match coll {
        Some(c) => (flatten(&c), reported, true),
        None => (vec![], reported, false),
    }
}

type CacheMap<T> = Mutex<HashMap<(usize, String), (Instant, T)>>;
static CATEGORY_CACHE: LazyLock<CacheMap<CategoryDirectory>> = LazyLock::new(Default::default);
static GROUP_CACHE: LazyLock<CacheMap<GroupDirectory>> = LazyLock::new(Default::default);

fn client_id(c: &Arc<HttpClient>) -> usize {
    Arc::as_ptr(c) as usize
}

fn cache_get<T: Clone>(cache: &CacheMap<T>, c: &Arc<HttpClient>, key: &str) -> Option<T> {
    let mut m = cache.lock().unwrap();
    let k = (client_id(c), key.to_string());
    match m.get(&k) {
        Some((exp, v)) if *exp > Instant::now() => Some(v.clone()),
        Some(_) => {
            m.remove(&k);
            None
        }
        None => None,
    }
}

fn cache_put<T>(cache: &CacheMap<T>, c: &Arc<HttpClient>, key: &str, v: T, ttl: i64) {
    if ttl <= 0 {
        return;
    }
    cache.lock().unwrap().insert(
        (client_id(c), key.to_string()),
        (Instant::now() + Duration::from_millis(ttl as u64), v),
    );
}

enum Fetch {
    Ok(Value),
    Deadline,
    Budget,
    Err(anyhow::Error),
}

struct Runner<'a> {
    client: &'a Arc<HttpClient>,
    kind: &'static str,
    interval: u64,
    deadline: Instant,
    requests: i64,
    max_requests: i64,
}

impl Runner<'_> {
    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
    async fn run<F: std::future::Future<Output = anyhow::Result<Value>>>(
        &mut self,
        f: F,
        budgeted: bool,
    ) -> Fetch {
        if budgeted && self.requests >= self.max_requests {
            return Fetch::Budget;
        }
        self.requests += 1;
        let key = format!("directory:{}:{}", client_id(self.client), self.kind);
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, with_rate_limit(&key, self.interval, f)).await {
            Ok(Ok(v)) => Fetch::Ok(v),
            Ok(Err(e)) => {
                if self.expired() {
                    Fetch::Deadline
                } else {
                    Fetch::Err(e)
                }
            }
            Err(_) => Fetch::Deadline,
        }
    }
}

fn term_matches(cat: &Value, folded: &Option<String>) -> bool {
    match folded {
        None => true,
        Some(t) => {
            let name = cat["name"].as_str().unwrap_or("").to_lowercase();
            let slug = cat["slug"].as_str().unwrap_or("").to_lowercase();
            name.contains(t) || slug.contains(t)
        }
    }
}

pub async fn fetch_all_categories(
    client: &Arc<HttpClient>,
    authenticated: bool,
    term: Option<&str>,
    o: &TraversalOptions,
) -> anyhow::Result<CategoryDirectory> {
    let max_pages = bounded_int(o.max_pages, DEFAULT_MAX_PAGES, 1, DEFAULT_MAX_PAGES);
    let max_requests = bounded_int(o.max_requests, DEFAULT_MAX_PAGES, 1, DEFAULT_MAX_PAGES);
    let max_results = bounded_int(o.max_results, 1000, 1, 10_000) as usize;
    let deadline_ms = bounded_int(o.deadline_ms, DEFAULT_DEADLINE_MS, 1, 120_000);
    let ttl = bounded_int(o.cache_ttl_ms, DEFAULT_CACHE_TTL_MS, 0, 300_000);
    let interval = bounded_int(o.request_interval_ms, DEFAULT_REQUEST_INTERVAL_MS, 0, 5_000) as u64;
    let term = term
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let folded = term.as_ref().map(|t| t.to_lowercase());
    let key = json_key(&[
        ("authenticated", Some(json!(authenticated))),
        ("deadline_ms", Some(json!(deadline_ms))),
        ("max_pages", Some(json!(max_pages))),
        ("max_requests", Some(json!(max_requests))),
        ("max_results", Some(json!(max_results))),
        ("term", term.clone().map(Value::String)),
    ]);
    if let Some(c) = cache_get(&CATEGORY_CACHE, client, &key) {
        return Ok(c);
    }
    let mut r = Runner {
        client,
        kind: "categories",
        interval,
        deadline: Instant::now() + Duration::from_millis(deadline_ms as u64),
        requests: 0,
        max_requests,
    };
    let mut categories: Vec<Value> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut pages = 0i64;
    let mut reported: Option<i64> = None;
    let mut post_mode = true;
    let done = |cats: Vec<Value>, meta: Value| CategoryDirectory {
        categories: cats,
        meta,
    };

    let mut page = 1i64;
    while page <= max_pages {
        if r.expired() {
            return Ok(done(
                categories.clone(),
                incomplete(categories.len(), reported, pages, "deadline", None),
            ));
        }
        if r.requests >= max_requests {
            return Ok(done(
                categories.clone(),
                incomplete(categories.len(), reported, pages, "page_limit", None),
            ));
        }
        let fetch = if post_mode {
            let mut body = Map::new();
            if let Some(t) = &term {
                body.insert("term".into(), json!(t));
            }
            body.insert("page".into(), json!(page));
            body.insert("limit".into(), json!(CATEGORY_PAGE_SIZE));
            body.insert("include_subcategories".into(), json!(true));
            r.run(
                client.post("/categories/search.json", Value::Object(body)),
                true,
            )
            .await
        } else {
            let mut p = Params::new();
            p.set("include_subcategories", "true");
            p.set("page", page.to_string());
            r.run(
                client.get(&format!("/categories.json?{}", p.encode())),
                true,
            )
            .await
        };
        let body = match fetch {
            Fetch::Ok(b) => b,
            Fetch::Deadline => {
                return Ok(done(
                    categories.clone(),
                    incomplete(categories.len(), reported, pages, "deadline", None),
                ));
            }
            Fetch::Budget => {
                return Ok(done(
                    categories.clone(),
                    incomplete(categories.len(), reported, pages, "page_limit", None),
                ));
            }
            Fetch::Err(e) => {
                if page == 1 && fallback_allowed(&e) {
                    if post_mode {
                        post_mode = false;
                        continue;
                    }
                    let reason = if authenticated {
                        "legacy_site_json"
                    } else {
                        "anonymous_fallback"
                    };
                    // legacy /site.json fallback
                    let res = r
                        .run(client.get_cached("/site.json", ttl.max(0) as u64), true)
                        .await;
                    match res {
                        Fetch::Ok(body) => {
                            pages += 1;
                            let (records, _, valid) = category_page(&body);
                            if !valid {
                                if pages > 0 {
                                    return Ok(done(
                                        categories.clone(),
                                        incomplete(
                                            categories.len(),
                                            reported,
                                            pages,
                                            "upstream_error",
                                            Some("Malformed category directory wrapper".into()),
                                        ),
                                    ));
                                }
                                anyhow::bail!("Malformed category directory wrapper");
                            }
                            let mut out = Vec::new();
                            for raw in &records {
                                match transform_category(raw) {
                                    Ok(c) => {
                                        if term_matches(&c, &folded) {
                                            out.push(c)
                                        }
                                    }
                                    Err(msg) => {
                                        return Ok(done(
                                            categories.clone(),
                                            incomplete(
                                                categories.len(),
                                                reported,
                                                pages,
                                                "upstream_error",
                                                Some(msg),
                                            ),
                                        ));
                                    }
                                }
                            }
                            out.truncate(max_results);
                            let n = out.len();
                            let result = done(out, incomplete(n, None, pages, reason, None));
                            cache_put(&CATEGORY_CACHE, client, &key, result.clone(), ttl);
                            return Ok(result);
                        }
                        Fetch::Deadline => {
                            return Ok(done(
                                categories.clone(),
                                incomplete(categories.len(), reported, pages, "deadline", None),
                            ));
                        }
                        Fetch::Budget => {
                            return Ok(done(
                                categories.clone(),
                                incomplete(categories.len(), reported, pages, "page_limit", None),
                            ));
                        }
                        Fetch::Err(e2) => {
                            if pages > 0 {
                                return Ok(done(
                                    categories.clone(),
                                    incomplete(
                                        categories.len(),
                                        reported,
                                        pages,
                                        "upstream_error",
                                        Some(e2.to_string()),
                                    ),
                                ));
                            }
                            return Err(e2);
                        }
                    }
                }
                if pages > 0 {
                    let result = done(
                        categories.clone(),
                        incomplete(
                            categories.len(),
                            reported,
                            pages,
                            "upstream_error",
                            Some(e.to_string()),
                        ),
                    );
                    cache_put(&CATEGORY_CACHE, client, &key, result.clone(), ttl);
                    return Ok(result);
                }
                return Err(e);
            }
        };
        pages += 1;
        if r.expired() {
            return Ok(done(
                categories.clone(),
                incomplete(categories.len(), reported, pages, "deadline", None),
            ));
        }
        let (records, page_reported, valid) = category_page(&body);
        if !valid {
            let result = done(
                categories.clone(),
                incomplete(
                    categories.len(),
                    reported,
                    pages,
                    "upstream_error",
                    Some("Malformed category directory wrapper".into()),
                ),
            );
            cache_put(&CATEGORY_CACHE, client, &key, result.clone(), ttl);
            return Ok(result);
        }
        let finish = |result: CategoryDirectory| {
            cache_put(&CATEGORY_CACHE, client, &key, result.clone(), ttl);
            Ok(result)
        };
        if !post_mode {
            let reason = if authenticated {
                "legacy_site_json"
            } else {
                "anonymous_fallback"
            };
            if records.is_empty() {
                return finish(done(
                    categories.clone(),
                    incomplete(categories.len(), None, pages, reason, None),
                ));
            }
            let mut new_ids = 0;
            let mut malformed = false;
            for raw in &records {
                match transform_category(raw) {
                    Ok(c) => {
                        let id = i64v(c.get("id")).unwrap_or(0);
                        if seen.contains(&id) {
                            continue;
                        }
                        seen.insert(id);
                        new_ids += 1;
                        if term_matches(&c, &folded) {
                            categories.push(c);
                        }
                    }
                    Err(_) => malformed = true,
                }
                if categories.len() >= max_results {
                    break;
                }
            }
            if malformed {
                return finish(done(
                    categories.clone(),
                    incomplete(
                        categories.len(),
                        None,
                        pages,
                        "upstream_error",
                        Some("Malformed category record".into()),
                    ),
                ));
            }
            if categories.len() >= max_results {
                categories.truncate(max_results);
                return finish(done(
                    categories.clone(),
                    incomplete(max_results, None, pages, "page_limit", None),
                ));
            }
            if new_ids == 0 {
                return finish(done(
                    categories.clone(),
                    incomplete(categories.len(), None, pages, "no_new_ids", None),
                ));
            }
            page += 1;
            continue;
        }
        if page_reported.is_some() {
            reported = page_reported;
        }
        if records.is_empty() {
            let complete = reported.is_none() || Some(categories.len() as i64) == reported;
            let meta = if complete {
                complete_meta(categories.len(), reported, pages)
            } else {
                incomplete(categories.len(), reported, pages, "total_mismatch", None)
            };
            return finish(done(categories.clone(), meta));
        }
        let mut new_ids = 0;
        let mut malformed = false;
        for raw in &records {
            match transform_category(raw) {
                Ok(c) => {
                    let id = i64v(c.get("id")).unwrap_or(0);
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.insert(id);
                    categories.push(c);
                    new_ids += 1;
                }
                Err(_) => malformed = true,
            }
            if categories.len() >= max_results {
                break;
            }
        }
        if malformed {
            return finish(done(
                categories.clone(),
                incomplete(
                    categories.len(),
                    reported,
                    pages,
                    "upstream_error",
                    Some("Malformed category record".into()),
                ),
            ));
        }
        if reported.is_some() && Some(categories.len() as i64) == reported {
            return finish(done(
                categories.clone(),
                complete_meta(categories.len(), reported, pages),
            ));
        }
        if categories.len() >= max_results {
            categories.truncate(max_results);
            return finish(done(
                categories.clone(),
                incomplete(max_results, reported, pages, "page_limit", None),
            ));
        }
        if new_ids == 0 {
            return finish(done(
                categories.clone(),
                incomplete(categories.len(), reported, pages, "no_new_ids", None),
            ));
        }
        page += 1;
    }
    let result = done(
        categories.clone(),
        incomplete(categories.len(), reported, pages, "page_limit", None),
    );
    cache_put(&CATEGORY_CACHE, client, &key, result.clone(), ttl);
    Ok(result)
}

fn json_key(entries: &[(&str, Option<Value>)]) -> String {
    let list: Vec<Value> = entries
        .iter()
        .filter_map(|(k, v)| v.clone().map(|v| json!([k, v])))
        .collect();
    serde_json::to_string(&list).unwrap_or_default()
}

fn valid_group(raw: &Value) -> bool {
    raw.is_object()
        && is_integer(get(raw, "id"))
        && num(get(raw, "id")).unwrap_or(0.0) > 0.0
        && get(raw, "name")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
}

pub async fn fetch_all_groups(
    client: &Arc<HttpClient>,
    o: &TraversalOptions,
) -> anyhow::Result<GroupDirectory> {
    let max_pages = bounded_int(o.max_pages, DEFAULT_MAX_PAGES, 1, DEFAULT_MAX_PAGES);
    let max_requests = bounded_int(o.max_requests, DEFAULT_MAX_PAGES, 1, DEFAULT_MAX_PAGES);
    let max_results = bounded_int(o.max_results, 2000, 1, 10_000) as usize;
    let deadline_ms = bounded_int(o.deadline_ms, DEFAULT_DEADLINE_MS, 1, 120_000);
    let ttl = bounded_int(o.cache_ttl_ms, DEFAULT_CACHE_TTL_MS, 0, 300_000);
    let interval = bounded_int(o.request_interval_ms, DEFAULT_REQUEST_INTERVAL_MS, 0, 5_000) as u64;
    let key = json_key(&[
        ("deadline_ms", Some(json!(deadline_ms))),
        ("max_pages", Some(json!(max_pages))),
        ("max_requests", Some(json!(max_requests))),
        ("max_results", Some(json!(max_results))),
    ]);
    if let Some(c) = cache_get(&GROUP_CACHE, client, &key) {
        return Ok(c);
    }
    let mut r = Runner {
        client,
        kind: "groups",
        interval,
        deadline: Instant::now() + Duration::from_millis(deadline_ms as u64),
        requests: 0,
        max_requests,
    };
    let mut groups: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    let mut pages = 0i64;
    let mut reported: Option<i64> = None;
    let mut extras: Option<Value> = None;
    let mut load_more: Option<Value> = None;
    macro_rules! out {
        ($groups:expr, $meta:expr, $trg:expr) => {
            GroupDirectory {
                groups: $groups,
                meta: $meta,
                extras: extras.clone(),
                total_rows_groups: $trg,
                load_more_groups: load_more.clone(),
            }
        };
    }
    for page in 0..max_pages {
        if r.expired() {
            return Ok(out!(
                groups.clone(),
                incomplete(groups.len(), reported, pages, "deadline", None),
                reported
            ));
        }
        if r.requests >= max_requests {
            return Ok(out!(
                groups.clone(),
                incomplete(groups.len(), reported, pages, "page_limit", None),
                reported
            ));
        }
        let body = match r
            .run(client.get(&format!("/groups.json?page={page}")), false)
            .await
        {
            Fetch::Ok(b) => b,
            Fetch::Deadline => {
                return Ok(out!(
                    groups.clone(),
                    incomplete(groups.len(), reported, pages, "deadline", None),
                    reported
                ));
            }
            Fetch::Budget => unreachable!(),
            Fetch::Err(e) => {
                if pages == 0 {
                    return Err(e);
                }
                let res = out!(
                    groups.clone(),
                    incomplete(
                        groups.len(),
                        reported,
                        pages,
                        "upstream_error",
                        Some(e.to_string())
                    ),
                    reported
                );
                cache_put(&GROUP_CACHE, client, &key, res.clone(), ttl);
                return Ok(res);
            }
        };
        pages += 1;
        if r.expired() {
            return Ok(out!(
                groups.clone(),
                incomplete(groups.len(), reported, pages, "deadline", None),
                reported
            ));
        }
        let Some(records) = get(&body, "groups").and_then(Value::as_array).cloned() else {
            let res = out!(
                groups.clone(),
                incomplete(
                    groups.len(),
                    reported,
                    pages,
                    "upstream_error",
                    Some("Malformed group directory wrapper".into())
                ),
                reported
            );
            cache_put(&GROUP_CACHE, client, &key, res.clone(), ttl);
            return Ok(res);
        };
        if let Some(t) = parse_reported_total(get(&body, "total_rows_groups")) {
            reported = Some(t);
        }
        if extras.is_none() {
            if let Some(e) = get(&body, "extras") {
                extras = Some(e.clone());
            }
        }
        load_more = Some(coalesce([def(&body, "load_more_groups")]));
        if records.is_empty() {
            let complete = reported.is_none() || Some(groups.len() as i64) == reported;
            let meta = if complete {
                complete_meta(groups.len(), reported, pages)
            } else {
                incomplete(groups.len(), reported, pages, "total_mismatch", None)
            };
            let res = out!(groups.clone(), meta, reported);
            cache_put(&GROUP_CACHE, client, &key, res.clone(), ttl);
            return Ok(res);
        }
        let mut new_ids = 0;
        let mut malformed = false;
        for raw in &records {
            if !valid_group(raw) {
                malformed = true;
                continue;
            }
            let id = i64v(get(raw, "id")).unwrap_or(0);
            if !seen.insert(id) {
                continue;
            }
            groups.push(raw.clone());
            new_ids += 1;
            if groups.len() >= max_results {
                break;
            }
        }
        let res = if malformed {
            Some(out!(
                groups.clone(),
                incomplete(
                    groups.len(),
                    reported,
                    pages,
                    "upstream_error",
                    Some("Malformed group record".into())
                ),
                reported
            ))
        } else if reported.is_some() && Some(groups.len() as i64) == reported {
            Some(out!(
                groups.clone(),
                complete_meta(groups.len(), reported, pages),
                reported
            ))
        } else if groups.len() >= max_results {
            groups.truncate(max_results);
            Some(out!(
                groups.clone(),
                incomplete(max_results, reported, pages, "page_limit", None),
                reported
            ))
        } else if new_ids == 0 {
            Some(out!(
                groups.clone(),
                incomplete(groups.len(), reported, pages, "no_new_ids", None),
                reported
            ))
        } else {
            None
        };
        if let Some(res) = res {
            cache_put(&GROUP_CACHE, client, &key, res.clone(), ttl);
            return Ok(res);
        }
    }
    let res = out!(
        groups.clone(),
        incomplete(groups.len(), reported, pages, "page_limit", None),
        reported
    );
    cache_put(&GROUP_CACHE, client, &key, res.clone(), ttl);
    Ok(res)
}
