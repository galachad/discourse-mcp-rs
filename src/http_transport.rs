//! Loopback Streamable HTTP transport with a single-client session model.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::logger::Logger;
use crate::server::DiscourseServer;

pub const LOOPBACK_HOST: &str = "127.0.0.1";
pub const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;

pub fn allowed_hosts(port: u16) -> Vec<String> {
    vec![
        format!("localhost:{port}"),
        format!("127.0.0.1:{port}"),
        format!("[::1]:{port}"),
    ]
}

pub fn allowed_origins(port: u16) -> Vec<String> {
    allowed_hosts(port)
        .into_iter()
        .map(|h| format!("http://{h}"))
        .collect()
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    closed: bool,
}

#[derive(Clone)]
struct AppState {
    port: u16,
    session: Arc<Mutex<Session>>,
    mcp: StreamableHttpService<DiscourseServer, LocalSessionManager>,
    logger: Arc<Logger>,
}

fn reject(status: StatusCode, message: &str, code: i64) -> Response {
    let body = json!({"jsonrpc": "2.0", "error": {"code": code, "message": message}, "id": null});
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn header_error(headers: &HeaderMap, port: u16) -> Option<String> {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match host {
        Some(h) if allowed_hosts(port).iter().any(|a| a == h) => {}
        other => {
            return Some(format!(
                "Invalid Host header: {}",
                other.unwrap_or("undefined")
            ));
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let o = origin.to_str().unwrap_or("");
        if !allowed_origins(port).iter().any(|a| a == o) {
            return Some(format!("Invalid Origin header: {o}"));
        }
    }
    None
}

fn is_initialize(body: &Value) -> bool {
    let check = |m: &Value| m.get("method").and_then(Value::as_str) == Some("initialize");
    match body {
        Value::Array(items) => items.iter().any(check),
        other => check(other),
    }
}

async fn health(State(st): State<AppState>) -> Response {
    let closed = st.session.lock().unwrap().closed;
    let (status, body) = if closed {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"status": "restart_required", "message": "The single supported MCP session has closed; restart the process for a new client."}),
        )
    } else {
        (
            StatusCode::OK,
            json!({"status": "ok", "session_model": "single_client"}),
        )
    };
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

async fn mcp(State(st): State<AppState>, req: Request) -> Response {
    if let Some(err) = header_error(req.headers(), st.port) {
        return reject(StatusCode::FORBIDDEN, &err, -32000);
    }
    if st.session.lock().unwrap().closed {
        return reject(
            StatusCode::GONE,
            "The single supported MCP session is closed; restart the Discourse MCP process before connecting a new client.",
            -32001,
        );
    }
    let (parts, body) = req.into_parts();
    let bytes = match to_bytes(body, MAX_HTTP_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return reject(
                StatusCode::PAYLOAD_TOO_LARGE,
                &format!("MCP request body exceeds {MAX_HTTP_BODY_BYTES} bytes"),
                -32000,
            );
        }
    };
    let method = parts.method.clone();
    let sent_session = parts
        .headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if method == Method::POST {
        if !bytes.is_empty() && serde_json::from_slice::<Value>(&bytes).is_err() {
            st.logger.error("Request handling error: invalid JSON");
            return reject(StatusCode::BAD_REQUEST, "Parse error: invalid JSON", -32700);
        }
        let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if is_initialize(&parsed) && st.session.lock().unwrap().id.is_some() {
            return reject(
                StatusCode::BAD_REQUEST,
                "Invalid Request: Server already initialized",
                -32600,
            );
        }
    }
    if let (Some(current), Some(sent)) =
        (st.session.lock().unwrap().id.clone(), sent_session.as_ref())
    {
        if &current != sent {
            return reject(StatusCode::NOT_FOUND, "Session not found", -32001);
        }
    }
    let req = Request::from_parts(parts, Body::from(bytes));
    let resp = match st.mcp.clone().oneshot(req).await {
        Ok(r) => r,
        Err(e) => {
            st.logger.error(&format!("Request handling error: {e}"));
            return reject(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal request handling error",
                -32603,
            );
        }
    };
    let ok = resp.status().is_success();
    {
        let mut s = st.session.lock().unwrap();
        if s.id.is_none() {
            if let Some(id) = resp
                .headers()
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
            {
                s.id = Some(id.to_string());
            }
        }
        if method == Method::DELETE && ok && s.id.is_some() && s.id == sent_session {
            s.closed = true;
        }
    }
    resp.map(Body::new)
}

async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"error": "Not found"}).to_string(),
    )
        .into_response()
}

pub fn router(server: DiscourseServer, port: u16, logger: Arc<Logger>) -> Router {
    let mut cfg = StreamableHttpServerConfig::default();
    cfg.json_response = true;
    cfg.allowed_hosts = allowed_hosts(port);
    cfg.allowed_origins = allowed_origins(port);
    cfg.max_request_body_bytes = MAX_HTTP_BODY_BYTES;
    let svc = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        cfg,
    );
    let state = AppState {
        port,
        session: Arc::new(Mutex::new(Session::default())),
        mcp: svc,
        logger,
    };
    Router::new()
        .route("/health", axum::routing::get(health))
        .route("/mcp", axum::routing::any(mcp))
        .route("/", axum::routing::any(mcp))
        .fallback(not_found)
        .with_state(state)
}

pub async fn serve(server: DiscourseServer, port: u16, logger: Arc<Logger>) -> anyhow::Result<()> {
    let app = router(server, port, logger.clone());
    let listener = tokio::net::TcpListener::bind((LOOPBACK_HOST, port)).await?;
    logger.info(&format!(
        "HTTP transport listening on {LOOPBACK_HOST}:{port}"
    ));
    logger.info(&format!(
        "Health check available at http://localhost:{port}/health"
    ));
    logger.info(&format!(
        "MCP endpoint available at http://localhost:{port}/mcp"
    ));
    axum::serve(listener, app)
        .with_graceful_shutdown(crate::shutdown_signal())
        .await?;
    logger.info("HTTP server closed");
    Ok(())
}
