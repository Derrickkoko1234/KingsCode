//! KingsCode's MCP tools for native providers: those whose agent loop the daemon runs itself
//! (SubQ today) instead of a CLI or ACP agent that speaks MCP on its own.
//!
//! [`KingsCodeTools`] takes a per-session grant from the same [`McpSessionProvider`] Claude Code
//! and ACP agents use, talks to the daemon's `/mcp` endpoint as an MCP client, and gives the
//! provider's loop everything it needs to offer the tools to its model: function definitions,
//! how each call is shown and approved, and running it. The server checks the token exactly as
//! for any other agent, so a native provider never gets more access than they do (delegated
//! children never exceed their parent's permissions, and the token dies with the session).
//!
//! A new native provider only has to (1) call [`KingsCodeTools::connect`] when its session
//! starts, (2) add [`KingsCodeTools::openai_functions`] (or its own encoding of
//! [`KingsCodeTools::tools`]) to its model request, and (3) hand any call [`KingsCodeTools::owns`]
//! to [`KingsCodeTools::call`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::mcp_access::{MCP_SERVER_NAME, McpLease, McpSessionProvider, lease_for_native};
use crate::tool_output::truncate_middle;

/// Model-facing names are `mcp__kingscode__<tool>`, the names Claude Code gives the same tools,
/// so the timeline, approvals and prompts read them the same way for every provider.
pub const TOOL_NAME_PREFIX: &str = "mcp__kingscode__";
const PROTOCOL_VERSION: &str = "2025-06-18";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Setup calls (`initialize`, `tools/list`) answer at once; tool calls may wait on the user
/// (`request_secret`) or a child (`delegate_task` in wait mode), so only cancellation ends them.
const SETUP_TIMEOUT: Duration = Duration::from_secs(15);
/// Tool output kept for the model, as for a native provider's own tools.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Largest response body read from the server.
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// KingsCode tools that only read state; they run without approval and in plan mode.
const READ_ONLY_TOOLS: [&str; 6] = [
    "orchestrator_capabilities",
    "preview_snapshot",
    "preview_status",
    "task_status",
    "thread_list",
    "thread_read",
];
/// Tools whose whole purpose is to involve the user, who answers them in the thread.
const USER_FACING_TOOLS: [&str; 2] = ["send_to_user", "request_secret"];

/// One tool from the server's `tools/list`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    /// The server's name, without [`TOOL_NAME_PREFIX`].
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// How a KingsCode tool call is shown and whether it needs the user's approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPresentation {
    /// ACP tool kind: `read` for read-only tools, `other` for the rest.
    pub kind: &'static str,
    /// The model-facing name, which the UI recognises as a KingsCode tool.
    pub title: String,
    pub needs_approval: bool,
}

/// A finished call's text for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallOutput {
    pub text: String,
    pub is_error: bool,
}

/// A live MCP session for one native agent session. Dropping it revokes the token.
pub struct KingsCodeTools {
    http: reqwest::Client,
    url: String,
    authorization: String,
    next_id: AtomicU64,
    tools: Vec<McpTool>,
    _lease: McpLease,
}

impl std::fmt::Debug for KingsCodeTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KingsCodeTools")
            .field("url", &self.url)
            .field("tools", &self.tools.len())
            .finish_non_exhaustive()
    }
}

impl KingsCodeTools {
    /// Grants the session access and lists the server's tools. `None` (logged) when there is
    /// no grant or the server can't be reached; the agent then runs without the tools.
    pub async fn connect(
        provider: &Arc<dyn McpSessionProvider>,
        thread_id: &str,
        provider_agent_id: &str,
    ) -> Option<Arc<Self>> {
        let Some((lease, grant)) = lease_for_native(provider, thread_id, provider_agent_id).await
        else {
            return None;
        };
        // The token is only ever sent to the daemon's own loopback listener.
        if !is_loopback_http(&grant.url) {
            warn!(
                thread_id,
                "refusing a KingsCode MCP grant that is not a loopback HTTP URL"
            );
            return None;
        }
        // Building any reqwest client panics without a rustls provider, even for plain HTTP.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let http = match reqwest::Client::builder()
            .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            // The server is the daemon's own loopback listener; a proxy must never see the token.
            .no_proxy()
            // A redirect would resend the token to wherever it points.
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(http) => http,
            Err(err) => {
                warn!(error = %err, "failed to build the KingsCode MCP client");
                return None;
            }
        };
        let mut client = Self {
            http,
            url: grant.url,
            authorization: format!("Bearer {}", grant.token),
            next_id: AtomicU64::new(1),
            tools: Vec::new(),
            _lease: lease,
        };
        match client.handshake().await {
            Ok(tools) => {
                client.tools = tools;
                Some(Arc::new(client))
            }
            Err(err) => {
                warn!(thread_id, error = %err, "KingsCode MCP tools are unavailable for this session");
                None
            }
        }
    }

    async fn handshake(&self) -> Result<Vec<McpTool>, String> {
        let init = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "kingscode-native", "version": env!("CARGO_PKG_VERSION") },
        });
        let setup = async {
            if let Err(err) = self.request("initialize", init).await {
                return Err(err);
            }
            if let Err(err) = self.notify("notifications/initialized").await {
                return Err(err);
            }
            self.request("tools/list", json!({})).await
        };
        let listed = match tokio::time::timeout(SETUP_TIMEOUT, setup).await {
            Ok(Ok(listed)) => listed,
            Ok(Err(err)) => return Err(err),
            Err(_) => return Err("the MCP server did not answer in time".to_string()),
        };
        let tools = parse_tools(&listed);
        if tools.is_empty() {
            return Err("the MCP server listed no usable tools".to_string());
        }
        Ok(tools)
    }

    /// The server's tools.
    pub fn tools(&self) -> &[McpTool] {
        &self.tools
    }

    /// Whether `model_name` (as the model called it) is one of these tools.
    pub fn owns(&self, model_name: &str) -> bool {
        self.server_name(model_name).is_some()
    }

    fn server_name<'a>(&self, model_name: &'a str) -> Option<&'a str> {
        let Some(name) = model_name.strip_prefix(TOOL_NAME_PREFIX) else {
            return None;
        };
        self.tools
            .iter()
            .any(|tool| tool.name == name)
            .then_some(name)
    }

    /// OpenAI Chat Completions `tools` entries. Plan mode gets only the read-only tools.
    pub fn openai_functions(&self, plan_mode: bool) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|tool| !plan_mode || is_read_only(&tool.name))
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": model_tool_name(&tool.name),
                        "description": tool.description,
                        "parameters": object_schema(&tool.input_schema),
                    },
                })
            })
            .collect()
    }

    /// How a call to `model_name` is shown and approved.
    pub fn present(model_name: &str) -> ToolPresentation {
        let name = match model_name.strip_prefix(TOOL_NAME_PREFIX) {
            Some(name) => name,
            None => model_name,
        };
        let read_only = is_read_only(name);
        ToolPresentation {
            kind: if read_only { "read" } else { "other" },
            title: model_tool_name(name),
            needs_approval: !read_only && !USER_FACING_TOOLS.contains(&name),
        }
    }

    /// Runs a call to `model_name` with `args`, ending early when `cancel` fires.
    pub async fn call(
        &self,
        model_name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> ToolCallOutput {
        let Some(name) = self.server_name(model_name) else {
            return ToolCallOutput {
                text: format!("Unknown tool '{model_name}'."),
                is_error: true,
            };
        };
        let params = json!({ "name": name, "arguments": args });
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                return ToolCallOutput { text: "Cancelled by the user.".to_string(), is_error: true };
            }
            result = self.request("tools/call", params) => result,
        };
        match result {
            Ok(result) => call_output(&result),
            Err(err) => ToolCallOutput {
                text: format!("The KingsCode tool '{name}' failed: {err}"),
                is_error: true,
            },
        }
    }

    async fn post(&self, body: &Value) -> Result<reqwest::Response, String> {
        let bytes = match serde_json::to_vec(body) {
            Ok(bytes) => bytes,
            Err(err) => return Err(format!("could not encode the request: {err}")),
        };
        let sent = self
            .http
            .post(&self.url)
            .header(reqwest::header::AUTHORIZATION, &self.authorization)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .header("MCP-Protocol-Version", PROTOCOL_VERSION)
            .body(bytes)
            .send()
            .await;
        match sent {
            Ok(response) if response.status().is_success() => Ok(response),
            Ok(response) => Err(format!("the MCP server answered {}", response.status())),
            Err(err) => Err(format!("could not reach the MCP server: {err}")),
        }
    }

    async fn notify(&self, method: &str) -> Result<(), String> {
        self.post(&json!({ "jsonrpc": "2.0", "method": method }))
            .await
            .map(|_| ())
    }

    /// Sends a JSON-RPC request and returns its `result`.
    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let response = match self
            .post(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await
        {
            Ok(response) => response,
            Err(err) => return Err(err),
        };
        let mut response = response;
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                        return Err("the MCP server's answer is too large".to_string());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(err) => return Err(format!("the MCP server's answer was cut off: {err}")),
            }
        }
        let reply: Value = match serde_json::from_slice(&bytes) {
            Ok(reply) => reply,
            Err(err) => return Err(format!("the MCP server's answer is not JSON: {err}")),
        };
        if let Some(error) = reply.get("error") {
            let message = match error.get("message").and_then(Value::as_str) {
                Some(message) => message.to_string(),
                None => error.to_string(),
            };
            return Err(message);
        }
        match reply.get("result") {
            Some(result) => Ok(result.clone()),
            None => Err("the MCP server's answer has no result".to_string()),
        }
    }
}

/// `mcp__kingscode__<name>`.
pub fn model_tool_name(name: &str) -> String {
    format!("{TOOL_NAME_PREFIX}{name}")
}

fn is_read_only(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
}

fn parse_tools(listed: &Value) -> Vec<McpTool> {
    let Some(tools) = listed.get("tools").and_then(Value::as_array) else {
        return Vec::new();
    };
    tools
        .iter()
        .filter_map(|tool| {
            let Some(name) = tool.get("name").and_then(Value::as_str).map(str::trim) else {
                return None;
            };
            // OpenAI-style function names: letters, digits, `_` and `-`, at most 64 in all.
            let valid = !name.is_empty()
                && TOOL_NAME_PREFIX.len() + name.len() <= 64
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !valid {
                warn!(
                    tool = name,
                    server = MCP_SERVER_NAME,
                    "skipping an MCP tool with an unusable name"
                );
                return None;
            }
            let description = match tool.get("description").and_then(Value::as_str) {
                Some(description) => description.to_string(),
                None => String::new(),
            };
            let input_schema = match tool.get("inputSchema") {
                Some(schema) => schema.clone(),
                None => json!({ "type": "object" }),
            };
            Some(McpTool {
                name: name.to_string(),
                description,
                input_schema,
            })
        })
        .collect()
}

/// The schema as a function's `parameters`, which must be an object schema.
fn object_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut map = map.clone();
            map.insert("type".to_string(), json!("object"));
            if !map.contains_key("properties") {
                map.insert("properties".to_string(), json!({}));
            }
            Value::Object(map)
        }
        _ => json!({ "type": "object", "properties": {} }),
    }
}

/// A `tools/call` result's text content, joined.
fn call_output(result: &Value) -> ToolCallOutput {
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    let text = match result.get("content").and_then(Value::as_array) {
        Some(blocks) => blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => block
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None => String::new(),
    };
    let text = if text.is_empty() {
        match result.get("structuredContent") {
            Some(structured) => structured.to_string(),
            None => "(no output)".to_string(),
        }
    } else {
        text
    };
    ToolCallOutput {
        text: truncate_middle(text, MAX_OUTPUT_BYTES),
        is_error,
    }
}

/// Whether `url` is plain HTTP to this machine.
pub(crate) fn is_loopback_http(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_use_the_claude_code_prefix() {
        assert_eq!(
            model_tool_name("delegate_task"),
            "mcp__kingscode__delegate_task"
        );
    }

    #[test]
    fn read_only_and_user_facing_tools_skip_approval() {
        let status = KingsCodeTools::present("mcp__kingscode__task_status");
        assert_eq!(status.kind, "read");
        assert!(!status.needs_approval);
        let secret = KingsCodeTools::present("mcp__kingscode__request_secret");
        assert_eq!(secret.kind, "other");
        assert!(!secret.needs_approval);
        let delegate = KingsCodeTools::present("mcp__kingscode__delegate_task");
        assert_eq!(delegate.kind, "other");
        assert!(delegate.needs_approval);
        assert_eq!(delegate.title, "mcp__kingscode__delegate_task");
    }

    #[test]
    fn listed_tools_skip_unusable_names() {
        let listed = json!({ "tools": [
            { "name": "delegate_task", "description": "d", "inputSchema": { "type": "object" } },
            { "name": "bad name" },
            { "name": "x".repeat(60) },
            { "description": "no name" },
        ]});
        let tools = parse_tools(&listed);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, ["delegate_task"]);
    }

    #[test]
    fn grants_must_point_at_loopback_http() {
        assert!(is_loopback_http("http://127.0.0.1:4321/mcp"));
        assert!(is_loopback_http("http://[::1]:4321/mcp"));
        assert!(is_loopback_http("http://localhost:4321/mcp"));
        assert!(!is_loopback_http("https://127.0.0.1:4321/mcp"));
        assert!(!is_loopback_http("http://example.com/mcp"));
        assert!(!is_loopback_http("http://10.0.0.2:4321/mcp"));
        assert!(!is_loopback_http("http://user:pw@127.0.0.1:4321/mcp"));
        assert!(!is_loopback_http("not a url"));
    }

    #[test]
    fn long_call_output_keeps_its_head_and_tail() {
        let text = format!(
            "{}{}",
            "a".repeat(MAX_OUTPUT_BYTES),
            "b".repeat(MAX_OUTPUT_BYTES)
        );
        let out = call_output(&json!({ "content": [{ "type": "text", "text": text }] }));
        assert!(out.text.len() < MAX_OUTPUT_BYTES + 100);
        assert!(out.text.starts_with('a'));
        assert!(out.text.ends_with('b'));
    }

    #[test]
    fn parameters_are_always_object_schemas() {
        assert_eq!(
            object_schema(&json!({ "properties": { "a": {} } })),
            json!({ "type": "object", "properties": { "a": {} } })
        );
        assert_eq!(
            object_schema(&json!(true)),
            json!({ "type": "object", "properties": {} })
        );
    }

    #[test]
    fn call_output_joins_text_and_keeps_the_error_flag() {
        let out = call_output(&json!({
            "content": [{ "type": "text", "text": "a" }, { "type": "image" }, { "type": "text", "text": "b" }],
            "isError": true,
        }));
        assert_eq!(
            out,
            ToolCallOutput {
                text: "a\nb".to_string(),
                is_error: true
            }
        );
        assert_eq!(call_output(&json!({})).text, "(no output)");
    }
}
