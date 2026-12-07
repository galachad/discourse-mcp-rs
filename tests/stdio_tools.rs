//! End-to-end tests over stdio against a mocked Discourse API.

mod common;

use common::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

fn with(base: &[String], extra: &[&str]) -> Vec<String> {
    let mut v = base.to_vec();
    v.extend(extra.iter().map(|s| s.to_string()));
    v
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_counts_follow_toolsets_and_write_gating() {
    let site = discourse().await;
    let base = api_key_args(&site.uri());
    let count = |base: &[String], extra: &[&str]| {
        let args = with(base, extra);
        Client::start(&refs(&args)).tool_names().len()
    };
    // Untethered: discourse_select_site is listed.
    let none = vec!["--log_level".to_string(), "silent".to_string()];
    assert_eq!(count(&none, &[]), 16, "default read-only");
    assert_eq!(count(&none, &["--allow_writes"]), 32, "default with writes");
    assert_eq!(count(&none, &["--toolsets", "all"]), 68, "all read-only");
    assert_eq!(
        count(&none, &["--toolsets", "all", "--allow_writes"]),
        143,
        "all with writes"
    );
    // Tethered with --site: discourse_select_site is hidden.
    assert_eq!(count(&base, &[]), 15);
    assert_eq!(count(&base, &["--toolsets", "all", "--allow_writes"]), 142);

    let args = with(&base, &[]);
    let names = Client::start(&refs(&args)).tool_names();
    assert!(names.contains(&"discourse_search".to_string()));
    assert!(
        !names.contains(&"discourse_create_post".to_string()),
        "writes must be hidden by default"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn search_sends_api_key_headers_and_projects_results() {
    let site = discourse().await;
    Mock::given(method("GET"))
        .and(path("/search.json"))
        .and(query_param("q", "rust"))
        .and(header("Api-Key", "KEY"))
        .and(header("Api-Username", "system"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "topics": [{ "id": 1, "slug": "a", "title": "A", "extra": 1 }, { "id": 2, "slug": "b", "title": "B" }]
        })))
        .expect(1)
        .mount(&site)
        .await;
    let args = api_key_args(&site.uri());
    let mut c = Client::start(&refs(&args));
    let out = c.call_json(
        "discourse_search",
        json!({ "query": "rust", "max_results": 1 }),
    );
    assert_eq!(
        out,
        json!({ "results": [{ "id": 1, "slug": "a", "title": "A" }], "meta": { "total": 1, "has_more": true } })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_api_key_auth_headers() {
    let site = discourse().await;
    Mock::given(method("GET"))
        .and(path("/search.json"))
        .and(header("User-Api-Key", "UK"))
        .and(header("User-Api-Client-Id", "CID"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "topics": [] })))
        .expect(1)
        .mount(&site)
        .await;
    let uri = site.uri();
    let pairs =
        json!([{ "site": uri, "user_api_key": "UK", "user_api_client_id": "CID" }]).to_string();
    let mut c = Client::start(&[
        "--site",
        &uri,
        "--log_level",
        "silent",
        "--auth_pairs",
        &pairs,
    ]);
    let out = c.call_json("discourse_search", json!({ "query": "x" }));
    assert_eq!(out["meta"]["total"], json!(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn input_validation_matches_the_original_format() {
    let site = discourse().await;
    let args = api_key_args(&site.uri());
    let mut c = Client::start(&refs(&args));
    let (err, text) = c.call("discourse_read_topic", json!({ "topic_id": "x" }));
    assert!(err);
    assert_eq!(
        text,
        "MCP error -32602: Input validation error: Invalid arguments for tool discourse_read_topic: Invalid input: expected number, received string at topic_id"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn upstream_errors_are_reported_as_tool_errors() {
    let site = discourse().await;
    Mock::given(method("GET"))
        .and(path("/search.json"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "errors": ["nope"] })))
        .mount(&site)
        .await;
    let args = api_key_args(&site.uri());
    let mut c = Client::start(&refs(&args));
    let (err, text) = c.call("discourse_search", json!({ "query": "x" }));
    assert!(err);
    assert!(text.contains("Search failed"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn create_post_requires_writes_and_posts_body() {
    let site = discourse().await;
    Mock::given(method("POST"))
        .and(path("/posts.json"))
        .and(body_partial_json(
            json!({ "topic_id": 5, "raw": "Hello from the Rust port" }),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({ "id": 99, "topic_id": 5, "post_number": 2, "topic_slug": "t" }),
            ),
        )
        .expect(1)
        .mount(&site)
        .await;
    let args = with(&api_key_args(&site.uri()), &["--allow_writes"]);
    let mut c = Client::start(&refs(&args));
    let (err, text) = c.call(
        "discourse_create_post",
        json!({ "topic_id": 5, "raw": "Hello from the Rust port" }),
    );
    assert!(!err, "{text}");
    assert!(text.contains("99") || text.contains("post"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_tools_refuse_without_admin_credentials() {
    let site = discourse().await;
    let uri = site.uri();
    let mut c = Client::start(&["--site", &uri, "--log_level", "silent", "--toolsets", "all"]);
    let (err, text) = c.call("discourse_list_webhooks", json!({}));
    assert!(err, "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn resources_and_prompts_are_listed() {
    let site = discourse().await;
    let args = api_key_args(&site.uri());
    let mut c = Client::start(&refs(&args));
    let r = c.request("resources/templates/list", json!({}));
    assert!(
        r["result"]["resourceTemplates"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{r}"
    );
    let p = c.request("prompts/list", json!({}));
    assert!(p["result"]["prompts"].is_array(), "{p}");
}
