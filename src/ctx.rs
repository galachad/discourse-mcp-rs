//! Shared state passed to every tool handler.

use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::logger::Logger;
use crate::site::SiteState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsMode {
    Auto,
    DiscourseApiOnly,
    ToolExecApi,
}

impl ToolsMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "discourse_api_only" => Some(Self::DiscourseApiOnly),
            "tool_exec_api" => Some(Self::ToolExecApi),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::DiscourseApiOnly => "discourse_api_only",
            Self::ToolExecApi => "tool_exec_api",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub allow_writes: bool,
    pub tools_mode: ToolsMode,
    pub toolsets: Option<Vec<String>>,
    pub hide_select_site: bool,
    pub default_search_prefix: Option<String>,
    pub allowed_upload_paths: Option<Vec<String>>,
    pub show_emails: bool,
    pub max_read_length: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            allow_writes: false,
            tools_mode: ToolsMode::Auto,
            toolsets: None,
            hide_select_site: false,
            default_search_prefix: None,
            allowed_upload_paths: None,
            show_emails: false,
            max_read_length: 50_000,
        }
    }
}

/// A tool discovered through the Discourse Tool Execution API (`/ai/tools`).
#[derive(Clone, Debug)]
pub struct RemoteTool {
    /// MCP-safe name (`remote_*`).
    pub safe_name: String,
    /// Upstream tool name.
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

pub struct Ctx {
    pub site: Arc<SiteState>,
    pub logger: Arc<Logger>,
    pub opts: Options,
    pub remote_tools: Mutex<Vec<RemoteTool>>,
    /// Bumped whenever the tool list changes (remote discovery).
    pub tools_changed: tokio::sync::watch::Sender<u64>,
}

impl Ctx {
    pub fn new(site: Arc<SiteState>, logger: Arc<Logger>, opts: Options) -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(0);
        Self {
            site,
            logger,
            opts,
            remote_tools: Mutex::new(Vec::new()),
            tools_changed: tx,
        }
    }

    pub fn max_read(&self) -> usize {
        self.opts.max_read_length
    }

    pub fn search_query(&self, q: &str) -> String {
        match &self.opts.default_search_prefix {
            Some(p) if !p.is_empty() => format!("{p} {q}"),
            _ => q.to_string(),
        }
    }
}
