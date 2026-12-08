//! JSON-RPC 2.0 handling for the MCP server: `initialize`, `ping`, `tools/list`, `tools/call`
//! and the `notifications/*` messages. Transport (HTTP, auth) lives in `mod.rs`.

use std::sync::Arc;

use kingscode_protocol::RuntimeMode;
use serde_json::{Value, json};

use super::tools::{self, ToolContext, ToolResult, peers};
use crate::DaemonState;
use crate::peer_access::PeerPrincipal;

/// MCP identities share framing but never share tool dispatch or a synthetic local thread.
pub(super) enum Caller<'a> {
    Local(&'a ToolContext),
    Peer {
        state: &'a Arc<DaemonState>,
        principal: &'a PeerPrincipal,
        mode_limit: Option<RuntimeMode>,
    },
}

impl Caller<'_> {
    fn server_info(&self) -> (&str, &'static str) {
        match self {
            Self::Local(ctx) => (&ctx.state.app_version, SERVER_INSTRUCTIONS),
            Self::Peer { state, .. } => (
                &state.app_version,
                "Use only the tools authorized by this KingsCode peer link.",
            ),
        }
    }

    async fn list(&self) -> Vec<Value> {
        match self {
            Self::Local(ctx) => tools::list(ctx).await,
            Self::Peer { principal, .. } => peers::inbound_specs(principal),
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> Option<ToolResult> {
        match self {
            Self::Local(ctx) => tools::call(ctx, name, arguments).await,
            Self::Peer {
                state,
                principal,
                mode_limit,
            } => peers::inbound_call(state, principal, *mode_limit, name, &arguments).await,
        }
    }
}

const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
/// MCP revisions this server speaks. A client asking for one gets it back; anything else is
/// answered with the latest, which the client then accepts or disconnects.
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] =
    [LATEST_PROTOCOL_VERSION, "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

const SERVER_INSTRUCTIONS: &str = "KingsCode app tools. Use request_secret to ask the user for a credential instead of asking in chat, send_to_user to show the user a message in the thread, report_background_task to keep work you left running (a command, a watch, a subagent) visible in the background-work bar, and preview_open/preview_navigate/preview_snapshot/preview_act/preview_evaluate/preview_wait_for to inspect and test web apps in the shared preview browser.";

fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A JSON-RPC error response; `id` is `null` when the request id could not be read.
pub(super) fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The error answering a body that is not JSON.
pub(super) fn parse_error() -> Value {
    error_response(Value::Null, PARSE_ERROR, "Parse error")
}

fn negotiated_version(requested: Option<&str>) -> &'static str {
    if let Some(requested) = requested
        && let Some(version) = SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|version| *version == requested)
    {
        return version;
    }
    LATEST_PROTOCOL_VERSION
}

fn tool_result_json(result: ToolResult) -> Value {
    match result {
        // The JSON text is what clients (and the timeline) read the outcome from.
        ToolResult::Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "isError": false,
        }),
        ToolResult::OkWithImages { value, images } => {
            let mut content = Vec::with_capacity(1 + images.len());
            content.push(json!({ "type": "text", "text": value.to_string() }));
            for img in images {
                content.push(json!({
                    "type": "image",
                    "mimeType": img.mime_type,
                    "data": img.data,
                }));
            }
            json!({
                "content": content,
                "isError": false,
            })
        }
        ToolResult::Err(message) => json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        }),
    }
}

async fn call_tool(caller: &Caller<'_>, id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(id, INVALID_PARAMS, "tools/call needs a tool name");
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return error_response(id, INVALID_PARAMS, "Tool arguments must be an object"),
    };
    match caller.call(name, arguments).await {
        Some(result) => success(id, tool_result_json(result)),
        None => match caller {
            Caller::Local(_) => {
                error_response(id, INVALID_PARAMS, &format!("Unknown tool: {name}"))
            }
            Caller::Peer { .. } => {
                error_response(id, INVALID_PARAMS, "Tool unavailable to this peer")
            }
        },
    }
}

/// Answers one JSON-RPC message; `None` for notifications and client responses, which get no
/// reply.
pub(super) async fn handle_message(caller: &Caller<'_>, message: Value) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "Invalid Request",
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        let id = match object.get("id") {
            Some(id) => id.clone(),
            None => Value::Null,
        };
        return Some(error_response(
            id,
            INVALID_REQUEST,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // A response to a server request; the server sends none.
        return None;
    };
    let id = match object.get("id") {
        None | Some(Value::Null) => return None,
        Some(id) if id.is_string() || id.is_number() => id.clone(),
        Some(_) => {
            return Some(error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: id must be a string or number",
            ));
        }
    };
    let null = Value::Null;
    let params = match object.get("params") {
        Some(params) => params,
        None => &null,
    };
    let (version, instructions) = caller.server_info();
    Some(match method {
        "initialize" => success(
            id,
            json!({
                "protocolVersion": negotiated_version(
                    params.get("protocolVersion").and_then(Value::as_str)
                ),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "kingscode", "version": version },
                "instructions": instructions,
            }),
        ),
        "ping" => success(id, json!({})),
        "tools/list" => success(id, json!({ "tools": caller.list().await })),
        "tools/call" => call_tool(caller, id, params).await,
        _ => error_response(id, METHOD_NOT_FOUND, &format!("Method not found: {method}")),
    })
}
