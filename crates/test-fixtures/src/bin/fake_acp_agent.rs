//! Deterministic fake ACP agent over NDJSON stdio for testing protocol
//! handshakes, streaming updates, approvals, cancellation, malformed frames,
//! unknown agent->client requests, PGID escalation kills, auth discovery, and
//! session config options.
//!
//! Flags: `--signed-out` (no `auth/status`; `session/new` demands sign-in),
//! `--legacy-models` (`models` + `session/set_model` instead of config options), and
//! `--late-auth-status` (`auth/status` answers "unknown", then an `auth/status_update`
//! notification reports the real state, as codex-acp does).

use std::io::{self, BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use kingscode_test_fixtures::TINY_PNG_BASE64;
use serde_json::{Value, json};

fn write_frame(frame: &Value) {
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    if let Ok(line) = serde_json::to_string(frame) {
        let _ = writeln!(handle, "{line}");
        let _ = handle.flush();
    }
}

fn write_raw_line(line: &str) {
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    let _ = writeln!(handle, "{line}");
    let _ = handle.flush();
}

fn send_result(id: &Value, result: Value) {
    write_frame(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }));
}

fn send_error(id: &Value, code: i64, message: &str) {
    write_frame(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    }));
}

fn send_session_update(session_id: &str, update: Value) {
    write_frame(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": update,
        }
    }));
}

fn extract_prompt_text_and_images(params: &Value) -> (String, usize) {
    let mut out = String::new();
    let mut image_count = 0usize;
    if let Some(prompt) = params.get("prompt").and_then(Value::as_array) {
        for block in prompt {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(text);
                    }
                }
                Some("image")
                    if block.get("data").and_then(Value::as_str).is_some()
                        && block.get("mimeType").and_then(Value::as_str).is_some() =>
                {
                    image_count += 1;
                }
                _ => {}
            }
        }
    }
    (out, image_count)
}

fn wait_for_response_or_cancel(rx: &Receiver<Value>, target_id: &str) -> (Option<Value>, bool) {
    loop {
        match rx.recv() {
            Ok(msg) => {
                if msg.get("method").and_then(Value::as_str) == Some("session/cancel") {
                    // Continue waiting briefly so client's cancelled permission response arrives,
                    // or return immediately if this is the response itself.
                    continue;
                }
                let matches_id = msg.get("id").and_then(Value::as_str) == Some(target_id)
                    || msg
                        .get("id")
                        .and_then(Value::as_i64)
                        .map(|n| n.to_string())
                        .as_deref()
                        == Some(target_id);
                if matches_id {
                    let is_cancelled = msg
                        .pointer("/result/outcome/outcome")
                        .and_then(Value::as_str)
                        == Some("cancelled")
                        || msg.pointer("/result/action").and_then(Value::as_str) == Some("cancel");
                    return (Some(msg), is_cancelled);
                }
            }
            Err(_) => return (None, false),
        }
    }
}

const LOGIN_SCRIPT: &str =
    "echo visit https://example.com/x; read line; echo got $line; [ \"$line\" != fail ]";

/// Session settings plus the setting requests received since the last report.
struct FakeSettings {
    model: String,
    effort: String,
    mode: String,
    no_plan_mode: bool,
    per_model_options: bool,
    has_elicitation_form: bool,
    received: Vec<String>,
    /// The `mcpServers` the client sent with `session/new` or `session/load`.
    mcp_servers: Value,
    inline_network_failed: bool,
    transient_error_once_failed: bool,
}

impl FakeSettings {
    fn modes_payload(&self) -> Value {
        json!({
            "currentModeId": self.mode,
            "availableModes": [
                { "id": "code", "name": "Code" },
                { "id": "plan", "name": "Plan" }
            ]
        })
    }

    fn config_options(&self) -> Value {
        if self.per_model_options {
            let mut options = vec![json!({
                "id": "model", "name": "Model", "category": "model", "type": "select",
                "currentValue": self.model,
                "options": [
                    { "value": "default", "name": "Default" },
                    { "value": "opus", "name": "Opus" }
                ]
            })];
            if self.model == "opus" {
                options.push(json!({
                    "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
                    "currentValue": self.effort,
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" },
                        { "value": "max", "name": "Max" },
                        { "value": "default", "name": "Default" }
                    ]
                }));
            }
            options.push(json!({
                "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
                "currentValue": self.mode,
                "options": [
                    { "value": "build", "name": "Build" },
                    { "value": "plan", "name": "Plan" }
                ]
            }));
            return Value::Array(options);
        }
        json!([
            {
                "id": "model", "name": "Model", "category": "model", "type": "select",
                "currentValue": self.model,
                "options": [
                    { "value": "default", "name": "Default" },
                    { "group": "large", "name": "Large", "options": [
                        { "value": "opus", "name": "Opus", "description": "Most capable" }
                    ] }
                ]
            },
            {
                "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
                "currentValue": self.effort,
                "options": [
                    { "value": "medium", "name": "Medium" },
                    { "value": "high", "name": "High" },
                    { "value": "rejected", "name": "Always rejected" },
                    { "value": "stall", "name": "Never answered" }
                ]
            },
            { "id": "verbose", "name": "Verbose", "type": "boolean", "currentValue": false }
        ])
    }
}

/// Fails the check (by recording it) if the client sends anything before this
/// setting request is answered.
fn record_early_messages(rx: &Receiver<Value>, settings: &mut FakeSettings) {
    if let Ok(early) = rx.recv_timeout(Duration::from_millis(100)) {
        let method = match early.get("method").and_then(Value::as_str) {
            Some(method) => method,
            None => "response",
        };
        settings.received.push(format!("early:{method}"));
    }
}

fn string_param<'a>(params: &'a Value, key: &str) -> &'a str {
    match params.get(key).and_then(Value::as_str) {
        Some(value) => value,
        None => "",
    }
}

fn handle_prompt(
    req_id: &Value,
    params: &Value,
    rx: &Receiver<Value>,
    next_agent_req_id: &mut u64,
    settings: &mut FakeSettings,
) {
    let session_id = match params.get("sessionId").and_then(Value::as_str) {
        Some(sid) => sid,
        None => "fake-session-1",
    };
    let (prompt_text, image_count) = extract_prompt_text_and_images(params);

    // Codex's usage-limit failure: a bare "Internal error" whose `data` names the limit.
    if prompt_text.contains("trigger_usage_limit") {
        write_frame(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32603,
                "message": "Internal error",
                "data": {
                    "message": "You've hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again later.",
                    "codexErrorInfo": "usageLimitExceeded"
                }
            }
        }));
        return;
    }
    if prompt_text.contains("trigger_background_tool_call") {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-bg-watch",
                "title": "gh run watch 47856482119",
                "kind": "execute",
                "status": "in_progress",
                "rawInput": { "command": "gh run watch 47856482119" }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Watching run in background." }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_inline_network_retry") {
        settings.inline_network_failed = true;
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-inline-net-1",
                "title": "Read file",
                "kind": "read",
                "status": "pending",
                "rawInput": { "path": "README.md" }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-inline-net-1",
                "status": "completed",
                "content": [{ "type": "content", "content": { "type": "text", "text": "ok" } }],
                "rawOutput": { "bytes": 2 }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {
                    "type": "text",
                    "text": "\n\u{26A0} There was a network issue connecting to the server, please try again.\n"
                }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if settings.inline_network_failed && prompt_text.contains("network interruption") {
        settings.inline_network_failed = false;
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Recovered after inline network warning." }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_transient_prompt_error_once") {
        if !settings.transient_error_once_failed {
            settings.transient_error_once_failed = true;
            send_error(req_id, -32603, "fetch failed: ECONNRESET");
        } else {
            settings.transient_error_once_failed = false;
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Recovered after prompt error." }
                }),
            );
            send_result(req_id, json!({ "stopReason": "end_turn" }));
        }
        return;
    }

    if prompt_text.contains("trigger_transient_prompt_error_always") {
        send_error(req_id, -32603, "fetch failed: ECONNRESET");
        return;
    }

    if prompt_text.contains("trigger_retrying_notification") {
        write_frame(&json!({
            "jsonrpc": "2.0",
            "method": "_session/retrying",
            "params": {
                "sessionId": session_id,
                "attempt": 1,
                "maxAttempts": 5,
                "retryDelayMs": 250,
                "category": "connection",
                "detail": "Temporary socket disconnect"
            }
        }));
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Back online." }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    // An ordinary rate limit, which is not a usage limit.
    if prompt_text.contains("trigger_plain_rate_limit") {
        send_error(req_id, -32603, "Rate limit exceeded");
        return;
    }

    if prompt_text.contains("trigger_hang") {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "hanging now..." }
            }),
        );
        // Deliberately ignore session/cancel to exercise PGID escalation teardown.
        loop {
            thread::sleep(Duration::from_secs(10));
        }
    }

    if prompt_text.starts_with("You write concise git commit messages.") {
        // Wrapped in prose and a code fence, as real agents often answer.
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "Here it is:\n```json\n{\"subject\": \"Add greeting file.\", " }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "\"body\": \"- adds hello.txt\"}\n```" }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("report_config") {
        let report = format!("applied: {}", settings.received.join(","));
        settings.received.clear();
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": report }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("report_codex_config") {
        let report = match std::env::var("CODEX_CONFIG") {
            Ok(val) => format!("codex_config: {val}"),
            Err(_) => "codex_config: <unset>".to_string(),
        };
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": report }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    // `report_mcp_servers` replies with the `mcpServers` the client sent when it opened the session.
    if prompt_text.contains("report_mcp_servers") {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": settings.mcp_servers.to_string() }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    // `kingscode_tool:<tool>:<json arguments>` calls the KingsCode MCP server the client offered
    // (first `http` entry of `mcpServers`) and replies with the raw answer.
    if let Some((_, tail)) = prompt_text.split_once("kingscode_tool:")
        && let Some((tool, arguments)) = tail.split_once(':')
    {
        let server = settings.mcp_servers.get(0);
        let url = server
            .and_then(|server| server.get("url"))
            .and_then(Value::as_str);
        let authorization = server
            .and_then(|server| server.pointer("/headers/0/value"))
            .and_then(Value::as_str);
        let reply = match (url, authorization) {
            (Some(url), Some(authorization)) => {
                kingscode_test_fixtures::call_mcp_tool(url, authorization, tool, arguments)
            }
            _ => "no kingscode mcp server offered".to_string(),
        };
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": reply }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("report_mode") {
        let report = format!(
            "mode={};received={}",
            settings.mode,
            settings.received.join(",")
        );
        settings.received.clear();
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": report }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("report_prompt_text") {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": prompt_text }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_exit_plan_mode")
        || prompt_text.contains("trigger_exit_plan_file:")
    {
        let raw_input = if let Some((_, tail)) = prompt_text.split_once("trigger_exit_plan_file:") {
            let path = match tail.split_whitespace().next() {
                Some(tok) => tok,
                None => "",
            };
            json!({
                "planFilePath": path,
                "plan": "Fallback raw plan"
            })
        } else {
            json!({
                "plan": "# ACP ExitPlanMode Plan\n1. Inspect\n2. Propose"
            })
        };
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-exit-plan-1",
                "title": "Approve Plan",
                "kind": "switch_mode",
                "status": "pending",
                "rawInput": raw_input
            }),
        );
        *next_agent_req_id += 1;
        let agent_req_id = format!("exit-plan-req-{}", *next_agent_req_id);
        write_frame(&json!({
            "jsonrpc": "2.0",
            "id": agent_req_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": session_id,
                "title": "Ready to code?",
                "toolCall": {
                    "toolCallId": "call-exit-plan-1",
                    "title": "Approve Plan",
                    "kind": "switch_mode",
                    "_meta": { "claudeCode": { "toolName": "ExitPlanMode" } },
                    "rawInput": raw_input
                },
                "options": [
                    { "optionId": "exit-plan-auto", "name": "Yes, auto-accept edits", "kind": "allow_once" },
                    { "optionId": "reject", "name": "No, keep planning", "kind": "reject_once" }
                ]
            }
        }));
        let (resp_opt, _) = wait_for_response_or_cancel(rx, &agent_req_id);
        let chosen = match resp_opt
            .as_ref()
            .and_then(|resp| resp.pointer("/result/outcome/optionId"))
            .and_then(Value::as_str)
        {
            Some(id) => id.to_string(),
            None => "none".to_string(),
        };
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": format!("exit_plan_outcome:{chosen}") }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_malformed") {
        write_raw_line("<<< NOT VALID JSON >>>");
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "future_extension_v99",
                "foo": { "bar": 123 }
            }),
        );
    }

    if prompt_text.contains("trigger_unknown_request") {
        *next_agent_req_id += 1;
        let agent_req_id = format!("agent-req-{}", *next_agent_req_id);
        write_frame(&json!({
            "jsonrpc": "2.0",
            "id": agent_req_id,
            "method": "fs/read_text_file",
            "params": { "sessionId": session_id, "path": "/tmp/nonexistent" }
        }));
        let (resp_opt, _) = wait_for_response_or_cancel(rx, &agent_req_id);
        let got_method_not_found = resp_opt.is_some_and(|resp| {
            resp.pointer("/error/code").and_then(Value::as_i64) == Some(-32601)
        });
        let ack = if got_method_not_found {
            "Handled -32601 cleanly."
        } else {
            "Unexpected response to unknown request."
        };
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": ack }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_elicitation_form") {
        *next_agent_req_id += 1;
        let agent_req_id = format!("elicit-form-req-{}", *next_agent_req_id);
        write_frame(&json!({
            "jsonrpc": "2.0",
            "id": agent_req_id,
            "method": "elicitation/create",
            "params": {
                "mode": "form",
                "sessionId": session_id,
                "message": "Choose deployment target",
                "requestedSchema": {
                    "type": "object",
                    "properties": {
                        "target": {
                            "type": "string",
                            "title": "Target",
                            "description": "Where should we deploy?",
                            "oneOf": [
                                { "const": "staging", "title": "Staging" },
                                { "const": "production", "title": "Production" }
                            ]
                        },
                        "target_custom": {
                            "type": "string",
                            "title": "Other",
                            "description": "Or enter a custom target."
                        }
                    }
                }
            }
        }));
        let (resp_opt, is_cancelled) = wait_for_response_or_cancel(rx, &agent_req_id);
        if is_cancelled {
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": format!("elicitation_cancelled:formCap={}", settings.has_elicitation_form) }
                }),
            );
            send_result(req_id, json!({ "stopReason": "cancelled" }));
            return;
        }
        let action = match resp_opt
            .as_ref()
            .and_then(|resp| resp.pointer("/result/action"))
            .and_then(Value::as_str)
        {
            Some(action) => action.to_string(),
            None => "unknown".to_string(),
        };
        let content = match resp_opt
            .as_ref()
            .and_then(|resp| resp.pointer("/result/content"))
            .cloned()
        {
            Some(value) => value,
            None => Value::Null,
        };
        let summary = json!({
            "action": action,
            "content": content,
            "formCap": settings.has_elicitation_form,
        });
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": format!("elicitation_reply:{summary}") }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_tool_images") {
        // A screenshot tool: the call starts with no content, then completes with text and
        // images in ACP content plus an MCP-style raw output that repeats the base64.
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-img-1",
                "title": "Take screenshot",
                "kind": "other",
                "status": "pending",
                "rawInput": { "filename": "home.png" }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-img-1",
                "status": "completed",
                "content": [
                    { "type": "content", "content": { "type": "text", "text": "Took a screenshot" } },
                    { "type": "content", "content": { "type": "image", "mimeType": "image/png", "data": TINY_PNG_BASE64 } },
                    { "type": "content", "content": { "type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zy8+" } }
                ],
                "rawOutput": { "content": [{ "type": "image", "mimeType": "image/png", "data": TINY_PNG_BASE64 }] }
            }),
        );
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "images_shown" }
            }),
        );
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_permission") {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-perm-1",
                "title": "Run shell command",
                "kind": "execute",
                "status": "pending",
                "rawInput": { "command": "echo hello" }
            }),
        );

        *next_agent_req_id += 1;
        let agent_req_id = format!("perm-req-{}", *next_agent_req_id);
        write_frame(&json!({
            "jsonrpc": "2.0",
            "id": agent_req_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": session_id,
                "toolCall": {
                    "toolCallId": "call-perm-1",
                    "title": "Run shell command: echo hello",
                    "kind": "execute",
                    "rawInput": { "command": "echo hello" }
                },
                "options": [
                    { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                    { "optionId": "reject_once", "name": "Reject", "kind": "reject_once" }
                ]
            }
        }));

        let (resp_opt, is_cancelled) = wait_for_response_or_cancel(rx, &agent_req_id);
        if is_cancelled {
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-perm-1",
                    "status": "cancelled"
                }),
            );
            send_result(req_id, json!({ "stopReason": "cancelled" }));
            return;
        }

        let selected_id = resp_opt
            .as_ref()
            .and_then(|resp| resp.pointer("/result/outcome/optionId"))
            .and_then(Value::as_str);

        if selected_id == Some("allow_once") {
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-perm-1",
                    "status": "completed",
                    "content": [{ "type": "content", "content": { "type": "text", "text": "hello\n" } }],
                    "rawOutput": { "exitCode": 0 }
                }),
            );
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Approved and executed." }
                }),
            );
        } else {
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-perm-1",
                    "status": "failed"
                }),
            );
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "Permission denied." }
                }),
            );
        }

        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    if prompt_text.contains("trigger_slow") {
        for idx in 0..20 {
            if let Ok(msg) = rx.try_recv()
                && msg.get("method").and_then(Value::as_str) == Some("session/cancel")
            {
                send_result(req_id, json!({ "stopReason": "cancelled" }));
                return;
            }
            send_session_update(
                session_id,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": format!("chunk-{idx} ") }
                }),
            );
            thread::sleep(Duration::from_millis(50));
        }
        send_result(req_id, json!({ "stopReason": "end_turn" }));
        return;
    }

    // Default happy-path streaming response with thought, text, tool call, plan, and usage.
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "agent_thought_chunk",
            "content": { "type": "text", "text": "Analyzing request..." }
        }),
    );
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "plan",
            "entries": [
                { "content": "Inspect prompt", "priority": "high", "status": "completed" },
                { "content": "Reply cleanly", "priority": "medium", "status": "in_progress" }
            ]
        }),
    );
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-read-1",
            "title": "Read README.md",
            "kind": "read",
            "status": "pending",
            "rawInput": { "path": "README.md" }
        }),
    );
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-read-1",
            "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "# KingsCode" } }],
            "rawOutput": { "bytes": 11 }
        }),
    );
    if image_count > 0 {
        send_session_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": format!("Received {image_count} image(s). ") }
            }),
        );
    }
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "Hello from " }
        }),
    );
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "fake-acp-agent!" }
        }),
    );
    send_session_update(
        session_id,
        json!({
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 200000,
            "cost": { "amount": 0.0021, "currency": "USD" }
        }),
    );
    send_result(req_id, json!({ "stopReason": "end_turn" }));
}

fn run_fake_login() -> ! {
    println!("visit https://example.com/x");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    let trimmed = line.trim();
    println!("got {trimmed}");
    let _ = io::stdout().flush();
    if trimmed == "fail" {
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn main() {
    if std::env::args().any(|arg| arg == "--fake-login") {
        run_fake_login();
    }
    let (tx, rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        let stdin = io::stdin();
        for line_res in stdin.lock().lines() {
            let Ok(line) = line_res else {
                break;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                && tx.send(parsed).is_err()
            {
                break;
            }
        }
    });

    let auth_required_mode =
        std::env::var("FAKE_ACP_MODE").ok().as_deref() == Some("auth_required");
    let has_flag = |flag: &str| std::env::args().any(|arg| arg == flag);
    let is_signed_out = has_flag("--signed-out");
    let uses_legacy_models = has_flag("--legacy-models");
    let reports_auth_late = has_flag("--late-auth-status");
    let agent_auth_only = has_flag("--agent-auth-only");
    let stall_auth = has_flag("--stall-auth");
    let no_plan_mode = has_flag("--no-plan-mode");
    let per_model_options = has_flag("--per-model-options");
    let advertises_mcp_http = has_flag("--mcp-http");
    let mut settings = FakeSettings {
        model: "default".to_string(),
        effort: if per_model_options {
            "default".to_string()
        } else {
            "medium".to_string()
        },
        mode: if per_model_options {
            "build".to_string()
        } else {
            "code".to_string()
        },
        no_plan_mode,
        per_model_options,
        has_elicitation_form: false,
        received: Vec::new(),
        mcp_servers: Value::Null,
        inline_network_failed: false,
        transient_error_once_failed: false,
    };
    let mut next_agent_req_id: u64 = 0;

    while let Ok(msg) = rx.recv() {
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            continue;
        };
        let req_id = match msg.get("id") {
            Some(id) => id.clone(),
            None => continue,
        };
        let params = match msg.get("params") {
            Some(p) => p.clone(),
            None => Value::Null,
        };

        match method {
            "initialize" => {
                if auth_required_mode {
                    send_error(&req_id, -32000, "Authentication required");
                    continue;
                }
                settings.has_elicitation_form = params
                    .pointer("/clientCapabilities/elicitation/form")
                    .is_some_and(Value::is_object);
                let mut auth_capabilities = json!({ "logout": {} });
                if !is_signed_out && let Some(map) = auth_capabilities.as_object_mut() {
                    map.insert("status".to_string(), json!({}));
                }
                let auth_methods = if agent_auth_only {
                    json!([
                        {
                            "id": "api-key",
                            "name": "API Key",
                            "_meta": { "api-key": { "provider": "openai" } }
                        },
                        {
                            "id": "chat-gpt",
                            "name": "ChatGPT",
                            "description": "Use ChatGPT to authenticate"
                        },
                        {
                            "id": "chat-gpt-device-code",
                            "name": "ChatGPT (device code)",
                            "description": "Sign in to ChatGPT by opening a verification page and entering a one-time code"
                        }
                    ])
                } else {
                    json!([
                        {
                            "id": "fake-login",
                            "name": "Fake Login",
                            "description": "Sign in to the fake agent",
                            "type": "terminal",
                            "args": ["--ignored"],
                            "_meta": { "terminal-auth": {
                                "command": if cfg!(windows) {
                                    match std::env::current_exe() {
                                        Ok(path) => path.to_string_lossy().into_owned(),
                                        Err(_) => "fake-acp-agent.exe".to_string(),
                                    }
                                } else {
                                    "/bin/sh".to_string()
                                },
                                "args": if cfg!(windows) {
                                    vec!["--fake-login", "--step"]
                                } else {
                                    vec!["-c", LOGIN_SCRIPT]
                                },
                                "label": "Fake Login"
                            } }
                        },
                        {
                            "id": "fake-console-login",
                            "name": "Console Login",
                            "type": "terminal",
                            "args": ["--console"]
                        },
                        { "id": "fake-api-key", "name": "API key" }
                    ])
                };
                send_result(
                    &req_id,
                    json!({
                        "protocolVersion": 1,
                        "agentInfo": { "name": "fake-acp-agent", "version": "9.9.9" },
                        "agentCapabilities": {
                            "loadSession": true,
                            "promptCapabilities": { "embeddedContext": true, "image": true },
                            "mcpCapabilities": { "http": advertises_mcp_http, "sse": false },
                            "auth": auth_capabilities,
                            "sessionCapabilities": { "close": {} }
                        },
                        "authMethods": auth_methods
                    }),
                );
            }
            "auth/status" if reports_auth_late => {
                send_result(&req_id, json!({ "state": "unknown" }));
                write_frame(&json!({
                    "jsonrpc": "2.0",
                    "method": "auth/status_update",
                    "params": {
                        "state": "authenticated",
                        "accounts": [{ "label": "Late Account", "active": true }]
                    }
                }));
            }
            "auth/status" => {
                // A request from the agent mid-handshake must be refused, not ignored.
                write_frame(&json!({
                    "jsonrpc": "2.0",
                    "id": "status-req",
                    "method": "session/request_permission",
                    "params": {}
                }));
                let (response, _) = wait_for_response_or_cancel(&rx, "status-req");
                if response.is_some_and(|reply| {
                    reply.pointer("/error/code").and_then(Value::as_i64) == Some(-32601)
                }) {
                    send_result(
                        &req_id,
                        json!({
                            "state": "authenticated",
                            "accounts": [
                                { "label": "Old Account", "active": false },
                                {
                                    "label": "Fake Pro",
                                    "active": true,
                                    "email": "dev@example.com",
                                    "organization": "Fake Org",
                                    "_meta": { "claudeCode": { "kind": "account", "plan": "pro" } }
                                }
                            ]
                        }),
                    );
                } else {
                    send_error(&req_id, -32603, "permission request was not refused");
                }
            }
            "session/new" => {
                settings.mcp_servers = match params.get("mcpServers") {
                    Some(servers) => servers.clone(),
                    None => Value::Null,
                };
                if is_signed_out {
                    send_error(&req_id, -32000, "Authentication required");
                } else if uses_legacy_models {
                    send_result(
                        &req_id,
                        json!({
                            "sessionId": "fake-session-1",
                            "models": {
                                "currentModelId": "small",
                                "availableModels": [
                                    { "modelId": "small", "name": "Small" },
                                    { "modelId": "large", "name": "Large" }
                                ]
                            }
                        }),
                    );
                } else {
                    let mut payload = json!({
                        "sessionId": "fake-session-1",
                        "configOptions": settings.config_options()
                    });
                    if !settings.no_plan_mode
                        && let Some(map) = payload.as_object_mut()
                    {
                        map.insert("modes".to_string(), settings.modes_payload());
                    }
                    send_result(&req_id, payload);
                    send_session_update(
                        "fake-session-1",
                        json!({
                            "sessionUpdate": "available_commands_update",
                            "availableCommands": [
                                {
                                    "name": "help",
                                    "description": "Show available agent commands"
                                },
                                {
                                    "name": "plan",
                                    "description": "Create an implementation plan",
                                    "input": { "hint": "<topic>" }
                                }
                            ]
                        }),
                    );
                }
            }
            "session/set_config_option" => {
                record_early_messages(&rx, &mut settings);
                let config_id = string_param(&params, "configId");
                let value = string_param(&params, "value");
                settings.received.push(format!("{config_id}={value}"));
                match (config_id, value) {
                    (_, "stall") => {}
                    (_, "rejected") => send_error(&req_id, -32602, "Value rejected"),
                    _ => {
                        if config_id == "model" {
                            settings.model = value.to_string();
                        } else if config_id == "effort" {
                            settings.effort = value.to_string();
                        }
                        send_result(
                            &req_id,
                            json!({ "configOptions": settings.config_options() }),
                        );
                    }
                }
            }
            "session/set_model" => {
                record_early_messages(&rx, &mut settings);
                let model = string_param(&params, "modelId");
                settings.received.push(format!("set_model={model}"));
                send_result(&req_id, json!({}));
            }
            "session/set_mode" => {
                record_early_messages(&rx, &mut settings);
                let mode_id = string_param(&params, "modeId");
                settings.mode = mode_id.to_string();
                settings.received.push(format!("set_mode={mode_id}"));
                send_session_update(
                    "fake-session-1",
                    json!({
                        "sessionUpdate": "current_mode_update",
                        "currentModeId": mode_id,
                    }),
                );
                send_result(&req_id, json!({}));
            }
            "session/close" | "auth/logout" => {
                send_result(&req_id, json!({}));
            }
            "authenticate" => {
                let method_id = string_param(&params, "methodId");
                if stall_auth {
                    continue;
                }
                if method_id == "chat-gpt-device-code" {
                    next_agent_req_id += 1;
                    let elicit_req_id = format!("elicit-req-{next_agent_req_id}");
                    write_frame(&json!({
                        "jsonrpc": "2.0",
                        "id": elicit_req_id,
                        "method": "elicitation/create",
                        "params": {
                            "mode": "url",
                            "url": "https://auth.example.com/device",
                            "message": "Sign in and enter this code: TEST-9876",
                            "elicitationId": "elicit-1"
                        }
                    }));
                    let (resp_opt, _) = wait_for_response_or_cancel(&rx, &elicit_req_id);
                    let accepted = resp_opt
                        .as_ref()
                        .and_then(|resp| resp.pointer("/result/action"))
                        .and_then(Value::as_str)
                        == Some("accept");
                    if accepted {
                        send_result(&req_id, json!({}));
                    } else {
                        send_error(&req_id, -32000, "Elicitation was not accepted");
                    }
                } else {
                    send_result(&req_id, json!({}));
                }
            }
            "session/load" => {
                let session_id = match params.get("sessionId").and_then(Value::as_str) {
                    Some(sid) => sid,
                    None => "fake-session-1",
                };
                // Emit historical replay updates prior to returning the session/load result.
                send_session_update(
                    session_id,
                    json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "Historical message replayed on load" }
                    }),
                );
                let mut payload = json!({
                    "sessionId": session_id,
                    "configOptions": settings.config_options()
                });
                if !settings.no_plan_mode
                    && let Some(map) = payload.as_object_mut()
                {
                    map.insert("modes".to_string(), settings.modes_payload());
                }
                send_result(&req_id, payload);
            }
            "session/prompt" => {
                handle_prompt(&req_id, &params, &rx, &mut next_agent_req_id, &mut settings);
            }
            _ => {
                send_error(&req_id, -32601, "Method not found");
            }
        }
    }
}
