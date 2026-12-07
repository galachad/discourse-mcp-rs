//! Shared helpers: a mocked Discourse API (wiremock) and an MCP stdio client
//! that drives the compiled `discourse-mcp` binary.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const BIN: &str = env!("CARGO_BIN_EXE_discourse-mcp");

/// A mock Discourse site answering `/about.json` (used for site validation).
pub async fn discourse() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/about.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "about": { "title": "Mock Forum", "version": "3.5.0" } })),
        )
        .mount(&server)
        .await;
    server
}

pub struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl Client {
    /// Spawn the server over stdio and complete the MCP handshake.
    pub fn start(args: &[&str]) -> Self {
        let mut child = Command::new(BIN)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn discourse-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut c = Client {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let init = c.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "it", "version": "1" } }),
        );
        assert!(init.get("result").is_some(), "initialize failed: {init}");
        c.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        c
    }

    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).unwrap();
            assert!(n > 0, "server closed stdout");
            let v: Value = serde_json::from_str(&line).expect("json line");
            if v.get("id") == Some(&json!(id)) {
                return v;
            }
        }
    }

    pub fn tool_names(&mut self) -> Vec<String> {
        let r = self.request("tools/list", json!({}));
        r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// Call a tool; returns (is_error, text of the first content item).
    pub fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.request("tools/call", json!({ "name": name, "arguments": args }));
        let res = &r["result"];
        (
            res["isError"].as_bool().unwrap_or(false),
            res["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        )
    }

    pub fn call_json(&mut self, name: &str, args: Value) -> Value {
        let (err, text) = self.call(name, args);
        assert!(!err, "{name} returned an error: {text}");
        serde_json::from_str(&text)
            .unwrap_or_else(|_| panic!("{name} returned non-JSON text: {text}"))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn api_key_args(site: &str) -> Vec<String> {
    vec![
        "--site".into(),
        site.into(),
        "--log_level".into(),
        "silent".into(),
        "--auth_pairs".into(),
        json!([{ "site": site, "api_key": "KEY", "api_username": "system" }]).to_string(),
    ]
}
