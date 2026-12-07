//! The MCP server handler: tools, resources and prompts.

use std::sync::Arc;

use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::catalog;
use crate::ctx::Ctx;
use crate::resources;
use crate::tools::args::Args;

#[derive(Clone)]
pub struct DiscourseServer {
    pub ctx: Arc<Ctx>,
}

impl DiscourseServer {
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self { ctx }
    }

    /// The current tool list as MCP JSON (built-ins, then remote tools).
    pub fn tool_list(&self) -> Vec<Value> {
        let mut out: Vec<Value> = catalog::registered(&self.ctx.opts)
            .iter()
            .map(|e| e.tool.clone())
            .collect();
        for t in self.ctx.remote_tools.lock().unwrap().iter() {
            out.push(json!({
                "name": t.safe_name,
                "title": t.name,
                "description": t.description,
                "inputSchema": t.input_schema,
            }));
        }
        out
    }

    /// Execute a tool call and return the `CallToolResult` JSON.
    pub async fn call(
        &self,
        name: &str,
        arguments: Option<serde_json::Map<String, Value>>,
    ) -> Value {
        let mut args = arguments.map(Value::Object).unwrap_or(Value::Null);
        crate::js::js_key_order(&mut args);
        let blanked = crate::tools::preprocess(name, &mut args);
        let registered = catalog::registered(&self.ctx.opts);
        if let Some(entry) = registered.iter().find(|e| e.name() == name) {
            let prepared = match catalog::prepare_args(name, entry.input_schema(), args) {
                Ok(mut m) => {
                    // zod keeps preprocessed-away keys present with an undefined value.
                    for k in blanked {
                        m.insert(k, Value::Null);
                    }
                    m
                }
                Err(e) => {
                    return crate::resp::text_error(format!(
                        "MCP error -32602: Input validation error: {e}"
                    ));
                }
            };
            let a = Args(prepared);
            let issues = crate::tools::refine(name, &a);
            if !issues.is_empty() {
                return crate::resp::input_error(name, &issues);
            }
            return match crate::tools::dispatch(&self.ctx, name, &a).await {
                Some(out) => out,
                None => {
                    crate::resp::text_error(format!("MCP error -32603: Tool {name} has no handler"))
                }
            };
        }
        let remote = self
            .ctx
            .remote_tools
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.safe_name == name)
            .cloned();
        if let Some(t) = remote {
            let args = match args {
                Value::Null => json!({}),
                other => other,
            };
            return crate::remote::call(&self.ctx, &t, args).await;
        }
        crate::resp::text_error(format!("MCP error -32602: Tool {name} not found"))
    }
}

fn to<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, McpError> {
    serde_json::from_value(v)
        .map_err(|e| McpError::internal_error(format!("serialization error: {e}"), None))
}

impl ServerHandler for DiscourseServer {
    fn get_info(&self) -> ServerConfig {
        let caps = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .enable_resources()
            .enable_prompts()
            .build();
        ServerConfig::new(caps).with_server_info(Implementation::new(
            "discourse-mcp-rs",
            env!("CARGO_PKG_VERSION"),
        ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        to(json!({ "tools": self.tool_list() }))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let before = *self.ctx.tools_changed.borrow();
        let out = self.call(&request.name, request.arguments).await;
        if *self.ctx.tools_changed.borrow() != before {
            let _ = context.peer.notify_tool_list_changed().await;
        }
        let result: CallToolResult = to(out)?;
        Ok(result.into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        to(json!({ "resources": resources::list(&self.ctx) }))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        to(json!({ "resourceTemplates": resources::templates() }))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        match resources::read(&self.ctx, request.uri.as_str()).await {
            Ok(v) => {
                let r: ReadResourceResult = to(v)?;
                Ok(r.into())
            }
            Err(resources::ReadError::NotFound) => Err(McpError::invalid_params(
                format!("MCP error -32602: Resource {} not found", request.uri),
                None,
            )),
            Err(resources::ReadError::Internal(m)) => Err(McpError::internal_error(m, None)),
        }
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, McpError> {
        to(json!({ "prompts": resources::prompts() }))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, McpError> {
        let args = request.arguments.clone();
        match resources::get_prompt(&request.name, args.as_ref()) {
            Some(v) => {
                let r: GetPromptResult = to(v)?;
                Ok(r.into())
            }
            None => Err(McpError::invalid_params(
                format!("MCP error -32602: Prompt {} not found", request.name),
                None,
            )),
        }
    }
}
