//! Streamable HTTP transport: loopback host checks, initialize, tools/list.

mod common;

use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn parse_body(text: &str) -> Value {
    if let Ok(v) = serde_json::from_str(text) {
        return v;
    }
    let data: String = text
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    serde_json::from_str(&data).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread")]
async fn http_transport_serves_a_single_session() {
    let site = common::discourse().await;
    let port = free_port();
    let mut args = common::api_key_args(&site.uri());
    args.extend([
        "--transport".into(),
        "http".into(),
        "--port".into(),
        port.to_string(),
    ]);
    let mut child = Command::new(common::BIN)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let http = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(up, "HTTP transport did not start");

    let health: Value = http
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        health,
        json!({ "status": "ok", "session_model": "single_client" })
    );

    let bad_host = http
        .post(format!("{base}/mcp"))
        .header("Host", "evil.example")
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), 403);

    let init = http
        .post(format!("{base}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "it", "version": "1" } } })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert!(init.status().is_success(), "{}", init.status());
    let session = init
        .headers()
        .get("mcp-session-id")
        .map(|v| v.to_str().unwrap().to_string())
        .expect("session id");
    let body = parse_body(&init.text().await.unwrap());
    assert_eq!(
        body["result"]["serverInfo"]["name"],
        json!("discourse-mcp-rs")
    );

    let post = |payload: Value| {
        http.post(format!("{base}/mcp"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("mcp-session-id", &session)
            .header("mcp-protocol-version", "2025-06-18")
            .body(payload.to_string())
            .send()
    };
    post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await
        .unwrap();
    let list = post(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .await
        .unwrap();
    let tools = parse_body(&list.text().await.unwrap());
    assert_eq!(
        tools["result"]["tools"].as_array().map(|a| a.len()),
        Some(15),
        "{tools}"
    );

    let again = http
        .post(format!("{base}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(
            json!({ "jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {} }).to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 400, "a second initialize must be rejected");

    let _ = child.kill();
    let _ = child.wait();
}
