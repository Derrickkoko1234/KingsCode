//! Deterministic fake Claude Code CLI binary matching the `2.1.332` NDJSON
//! `stream-json` control protocol, plus `--version` and `auth` subcommands.

use std::io::{self, BufRead, Write};
use std::process;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use kingscode_test_fixtures::TINY_PNG_BASE64;
use serde_json::{Value, json};

#[derive(Debug, Default)]
struct CliOptions {
    show_version: bool,
    print_mode: bool,
    auth_subcommand: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    resume: Option<String>,
    fork_session: bool,
    replay_user_messages: bool,
    permission_mode: Option<String>,
    permission_prompt_tool: Option<String>,
    has_system_note: bool,
    mcp_config: Option<String>,
    /// `--fake-startup-delay-ms`: wait this long before reading stdin, like a cold start
    /// on a busy machine.
    startup_delay_ms: Option<u64>,
}

fn parse_flag_value(
    arg: &str,
    flag: &str,
    rest: &mut impl Iterator<Item = String>,
) -> Option<Option<String>> {
    if arg == flag {
        return Some(rest.next());
    }
    let prefix = format!("{flag}=");
    if let Some(val) = arg.strip_prefix(&prefix) {
        return Some(Some(val.to_string()));
    }
    None
}

fn parse_cli_options() -> CliOptions {
    let mut opts = CliOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--version" || arg == "-v" {
            opts.show_version = true;
            continue;
        }
        if arg == "-p" || arg == "--print" {
            opts.print_mode = true;
            continue;
        }
        if arg == "--fork-session" {
            opts.fork_session = true;
            continue;
        }
        if arg == "--replay-user-messages" {
            opts.replay_user_messages = true;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--model", &mut args) {
            opts.model = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--effort", &mut args) {
            opts.effort = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--resume", &mut args) {
            opts.resume = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--permission-mode", &mut args) {
            opts.permission_mode = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--permission-prompt-tool", &mut args) {
            opts.permission_prompt_tool = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--mcp-config", &mut args) {
            opts.mcp_config = val;
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--fake-startup-delay-ms", &mut args) {
            opts.startup_delay_ms = val.and_then(|ms| ms.parse().ok());
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--append-system-prompt", &mut args) {
            if val.is_some_and(|text| !text.is_empty()) {
                opts.has_system_note = true;
            }
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--system-prompt", &mut args) {
            if val.is_some_and(|text| !text.is_empty()) {
                opts.has_system_note = true;
            }
            continue;
        }
        if let Some(val) = parse_flag_value(&arg, "--append-system-prompt-file", &mut args) {
            if val.is_some_and(|text| !text.is_empty()) {
                opts.has_system_note = true;
            }
            continue;
        }
        if parse_flag_value(&arg, "--output-format", &mut args).is_some()
            || parse_flag_value(&arg, "--input-format", &mut args).is_some()
        {
            continue;
        }
        if arg == "auth"
            && opts.auth_subcommand.is_none()
            && let Some(sub) = args.next()
        {
            opts.auth_subcommand = Some(sub);
        }
    }
    opts
}

fn is_signed_out() -> bool {
    std::env::var("FAKE_CLAUDE_SIGNED_OUT").ok().as_deref() == Some("1")
}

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

fn send_control_success(request_id: &str, response: Value) {
    write_frame(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response,
        }
    }));
}

fn send_control_error(request_id: &str, error: &str) {
    write_frame(&json!({
        "type": "control_response",
        "response": {
            "subtype": "error",
            "request_id": request_id,
            "error": error,
        }
    }));
}

fn send_assistant_text(session_id: &str, text: &str) {
    write_frame(&json!({
        "type": "assistant",
        "session_id": session_id,
        "message": {
            "role": "assistant",
            "content": [
                {
                    "type": "text",
                    "text": text
                }
            ]
        }
    }));
}

fn send_result_success(session_id: &str) {
    write_frame(&json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "session_id": session_id,
        "total_cost_usd": 0.0042,
        "usage": {
            "input_tokens": 120,
            "output_tokens": 45
        }
    }));
}

fn send_result_interrupted(session_id: &str) {
    write_frame(&json!({
        "type": "result",
        "subtype": "interrupted",
        "is_error": false,
        "stop_reason": "interrupted",
        "session_id": session_id
    }));
}

fn send_stream_block_start_thinking(session_id: &str, index: usize) {
    write_frame(&json!({
        "type": "stream_event",
        "session_id": session_id,
        "event": {
            "type": "content_block_start",
            "index": index,
            "content_block": {
                "type": "thinking",
                "thinking": ""
            }
        }
    }));
}

fn send_stream_thinking_delta(session_id: &str, index: usize, thinking: &str) {
    write_frame(&json!({
        "type": "stream_event",
        "session_id": session_id,
        "event": {
            "type": "content_block_delta",
            "index": index,
            "delta": {
                "type": "thinking_delta",
                "thinking": thinking
            }
        }
    }));
}

fn send_stream_block_start_text(session_id: &str, index: usize) {
    write_frame(&json!({
        "type": "stream_event",
        "session_id": session_id,
        "event": {
            "type": "content_block_start",
            "index": index,
            "content_block": {
                "type": "text",
                "text": ""
            }
        }
    }));
}

fn send_stream_text_delta(session_id: &str, index: usize, text: &str) {
    write_frame(&json!({
        "type": "stream_event",
        "session_id": session_id,
        "event": {
            "type": "content_block_delta",
            "index": index,
            "delta": {
                "type": "text_delta",
                "text": text
            }
        }
    }));
}

fn send_stream_block_stop(session_id: &str, index: usize) {
    write_frame(&json!({
        "type": "stream_event",
        "session_id": session_id,
        "event": {
            "type": "content_block_stop",
            "index": index
        }
    }));
}

fn extract_user_text(msg: &Value) -> String {
    let Some(content) = msg.pointer("/message/content") else {
        return String::new();
    };
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            let mut out = String::new();
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = block.get("text").and_then(Value::as_str)
                {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(text);
                }
            }
            out
        }
        _ => String::new(),
    }
}

fn control_request_info(msg: &Value) -> Option<(&str, &str, &Value)> {
    if msg.get("type").and_then(Value::as_str) != Some("control_request") {
        return None;
    }
    let request_id = match msg.get("request_id").and_then(Value::as_str) {
        Some(id) => id,
        None => "",
    };
    let request = match msg.get("request") {
        Some(req) => req,
        None => return None,
    };
    let subtype = match request.get("subtype").and_then(Value::as_str) {
        Some(sub) => sub,
        None => return None,
    };
    Some((request_id, subtype, request))
}

fn check_system_note_in_request(request: &Value, has_system_note: &mut bool) {
    for key in [
        "appendSystemPrompt",
        "append_system_prompt",
        "systemPrompt",
        "system_prompt",
    ] {
        if request
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|val| !val.trim().is_empty())
        {
            *has_system_note = true;
        }
    }
}

struct SessionState {
    session_id: String,
    model: String,
    effort: Option<String>,
    resume: Option<String>,
    fork_session: bool,
    replay_user_messages: bool,
    permission_mode: String,
    permission_prompt_tool: Option<String>,
    has_system_note: bool,
    /// Path given with `--mcp-config` (KingsCode's MCP server config file).
    mcp_config: Option<String>,
    emitted_init: bool,
    signed_out: bool,
    transient_result_failed: bool,
    /// `supportedDialogKinds` from `initialize`: the CLI asks only with declared dialogs.
    dialog_kinds: Vec<String>,
}

impl SessionState {
    fn handle_control_request(&mut self, request_id: &str, subtype: &str, request: &Value) {
        match subtype {
            "initialize" => {
                check_system_note_in_request(request, &mut self.has_system_note);
                self.dialog_kinds = match request
                    .get("supportedDialogKinds")
                    .and_then(Value::as_array)
                {
                    Some(kinds) => kinds
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                    None => Vec::new(),
                };
                let mut payload = json!({
                    "claude_code_version": "2.1.332",
                    "current_permission_mode": self.permission_mode,
                    "capabilities": ["ui_surface_v1"],
                    "commands": [
                        { "name": "review", "description": "Review changes", "argumentHint": "" },
                        { "name": "compact", "description": "Compact context", "argumentHint": "[instructions]" }
                    ],
                    "models": [
                        {
                            "value": "default",
                            "resolvedModel": "claude-opus-5-5",
                            "displayName": "Default (recommended)",
                            "description": "Opus 5.5 · Best for everyday, complex tasks",
                            "supportsEffort": true,
                            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"],
                            "supportsFastMode": true
                        },
                        {
                            "value": "sonnet",
                            "resolvedModel": "claude-sonnet-5-5",
                            "displayName": "Sonnet 5.5",
                            "description": "Fast everyday coding",
                            "supportsEffort": true,
                            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"],
                            "supportsFastMode": false
                        }
                    ]
                });
                if !self.signed_out
                    && let Some(map) = payload.as_object_mut()
                {
                    map.insert(
                        "account".to_string(),
                        json!({
                            "email": "dev@kingscode.test",
                            "organization": "KingsCode Test",
                            "subscriptionType": "max",
                            "apiProvider": "firstParty"
                        }),
                    );
                }
                send_control_success(request_id, payload);
            }
            "interrupt" => {
                send_control_success(request_id, json!({}));
            }
            "set_permission_mode" => {
                if let Some(mode) = request.get("mode").and_then(Value::as_str) {
                    self.permission_mode = mode.to_string();
                }
                send_control_success(request_id, json!({}));
            }
            "set_model" => {
                if let Some(model) = request.get("model").and_then(Value::as_str) {
                    self.model = model.to_string();
                }
                send_control_success(request_id, json!({}));
            }
            "get_context_usage" => {
                // Shape captured from Claude Code 2.1.337; `skills` leaves out `kind`, as older
                // CLIs do, and `messages` is the conversation, not instructions.
                send_control_success(
                    request_id,
                    json!({
                        "categories": [
                            { "id": "system_prompt", "name": "System prompt", "tokens": 50, "kind": "used" },
                            { "id": "system_tools", "name": "System tools", "tokens": 30, "kind": "used" },
                            { "id": "system_tools_deferred", "name": "System tools (deferred)", "tokens": 9000, "isDeferred": true, "kind": "deferred" },
                            { "id": "skills", "name": "Skills", "tokens": 20 },
                            { "id": "messages", "name": "Messages", "tokens": 400, "kind": "used" },
                            { "id": "autocompact_buffer", "name": "Autocompact buffer", "tokens": 33000, "kind": "buffer" },
                            { "id": "free_space", "name": "Free space", "tokens": 157000, "kind": "free" }
                        ],
                        "totalTokens": 500,
                        "maxTokens": 200000
                    }),
                );
            }
            _ => {
                send_control_error(
                    request_id,
                    &format!("Unsupported control request: {subtype}"),
                );
            }
        }
    }
}

fn permission_request_for_prompt(prompt_text: &str) -> (&'static str, Value) {
    if prompt_text.contains("trigger_permission_exit_plan") {
        return (
            "ExitPlanMode",
            json!({
                "plan": "# Claude ExitPlanMode Plan\n1. Inspect\n2. Verify"
            }),
        );
    }
    if prompt_text.contains("trigger_permission_git") {
        return (
            "Edit",
            json!({
                "file_path": ".git/config",
                "old_string": "a",
                "new_string": "b"
            }),
        );
    }
    if let Some((_, tail)) = prompt_text.split_once("trigger_permission_edit:") {
        let path = match tail.split_whitespace().next() {
            Some(token) if !token.is_empty() => token,
            _ => "src/main.rs",
        };
        return (
            "Edit",
            json!({
                "file_path": path,
                "old_string": "a",
                "new_string": "b"
            }),
        );
    }
    if let Some((_, tail)) = prompt_text.split_once("trigger_permission_cmd:") {
        let first_line = match tail.lines().next() {
            Some(line) => line.trim(),
            None => "",
        };
        let cmd = if first_line.is_empty() {
            "echo hello"
        } else {
            first_line
        };
        return ("Bash", json!({ "command": cmd }));
    }
    ("Bash", json!({ "command": "echo hello" }))
}

fn response_request_id(msg: &Value) -> Option<&str> {
    if let Some(id) = msg.pointer("/response/request_id").and_then(Value::as_str) {
        return Some(id);
    }
    msg.get("request_id").and_then(Value::as_str)
}

fn wait_for_control_response_or_interrupt(
    rx: &Receiver<Value>,
    target_request_id: &str,
    timeout: Duration,
    state: &mut SessionState,
) -> (Option<Value>, bool) {
    let deadline = Instant::now() + timeout;
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return (None, false);
        };
        match rx.recv_timeout(remaining) {
            Ok(msg) => {
                if let Some((req_id, subtype, request)) = control_request_info(&msg) {
                    if subtype == "interrupt" {
                        send_control_success(req_id, json!({}));
                        return (None, true);
                    }
                    state.handle_control_request(req_id, subtype, request);
                    continue;
                }
                if msg.get("type").and_then(Value::as_str) == Some("control_response")
                    && response_request_id(&msg) == Some(target_request_id)
                {
                    return (Some(msg), false);
                }
            }
            Err(_) => return (None, false),
        }
    }
}

fn handle_user_turn(msg: &Value, rx: &Receiver<Value>, state: &mut SessionState) {
    if !state.emitted_init {
        state.emitted_init = true;
        let cwd = match std::env::current_dir() {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(_) => ".".to_string(),
        };
        write_frame(&json!({
            "type": "system",
            "subtype": "init",
            "session_id": state.session_id,
            "cwd": cwd,
            "model": state.model,
            "permissionMode": state.permission_mode,
            "tools": ["Bash", "Read", "Edit", "Write"]
        }));
    }

    if state.replay_user_messages {
        let message_payload = match msg.get("message") {
            Some(inner) => inner.clone(),
            None => Value::Null,
        };
        write_frame(&json!({
            "type": "user",
            "isReplay": true,
            "session_id": state.session_id,
            "message": message_payload
        }));
    }

    let prompt_text = extract_user_text(msg);

    if prompt_text.contains("report_permission_mode") {
        send_assistant_text(
            &state.session_id,
            &format!("permission_mode={}", state.permission_mode),
        );
        send_result_success(&state.session_id);
        return;
    }

    // A run with nothing to report: the bot's whole final message is the quiet marker.
    if prompt_text.contains("trigger_quiet_reply") {
        send_assistant_text(&state.session_id, "[[kingscode:quiet]]");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_auth_required") {
        let err_msg = "Authentication required: run claude auth login";
        send_assistant_text(&state.session_id, err_msg);
        write_frame(&json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "session_id": state.session_id,
            "result": err_msg
        }));
        return;
    }

    // The account's usage limit refuses the request: a rejected `rate_limit_event` (reset 2100),
    // the CLI's notice, and a typed `result` error.
    // A `.fake-still-limited` file in the working directory keeps the account limited, so a
    // resume after the reset hits the limit again.
    let still_limited = prompt_text.contains("usage limit has reset")
        && std::path::Path::new(".fake-still-limited").exists();
    if prompt_text.contains("trigger_usage_limit") || still_limited {
        let notice = "You've hit your 5-hour limit \u{b7} resets 3pm (UTC)";
        write_frame(&json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "rejected",
                "resetsAt": 4_102_444_800_i64,
                "rateLimitType": "five_hour",
                "isUsingOverage": false
            },
            "uuid": "rate-limit-1",
            "session_id": state.session_id
        }));
        send_assistant_text(&state.session_id, notice);
        write_frame(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "api_error": "usage_limit_reached",
            "session_id": state.session_id,
            "result": notice
        }));
        return;
    }

    if prompt_text.contains("trigger_multi_request_usage") {
        // Two main-thread requests plus a subagent request; the result sums all of them.
        let assistant = |text: &str, parent: Option<&str>, input: u64, cache_read: u64| {
            json!({
                "type": "assistant",
                "session_id": state.session_id,
                "parent_tool_use_id": parent,
                "message": {
                    "role": "assistant",
                    "content": [{ "type": "text", "text": text }],
                    "usage": {
                        "input_tokens": input,
                        "cache_read_input_tokens": cache_read,
                        "cache_creation_input_tokens": 100,
                        "output_tokens": 10
                    }
                }
            })
        };
        write_frame(&assistant("step one", None, 1_000, 40_000));
        write_frame(&assistant("subagent", Some("toolu_task"), 5_000, 900_000));
        write_frame(&assistant("step two", None, 2_000, 41_000));
        write_frame(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "session_id": state.session_id,
            "total_cost_usd": 0.01,
            "usage": {
                "input_tokens": 8_000,
                "cache_read_input_tokens": 981_000,
                "cache_creation_input_tokens": 300,
                "output_tokens": 30
            },
            "modelUsage": { "m": { "contextWindow": 1_000_000 } }
        }));
        return;
    }

    if prompt_text.contains("trigger_api_retry") {
        write_frame(&json!({
            "type": "system",
            "subtype": "api_retry",
            "session_id": state.session_id,
            "attempt": 1,
            "max_retries": 5,
            "retry_delay_ms": 500,
            "error": "Connection error",
            "error_status": 503
        }));
        send_assistant_text(&state.session_id, "Recovered after api_retry.");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_transient_network_result_once") {
        if !state.transient_result_failed {
            state.transient_result_failed = true;
            write_frame(&json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "session_id": state.session_id,
                "result": "Connection error: ECONNRESET"
            }));
        } else {
            state.transient_result_failed = false;
            send_assistant_text(&state.session_id, "Recovered after transient result.");
            send_result_success(&state.session_id);
        }
        return;
    }

    if prompt_text.contains("trigger_transient_network_result_always") {
        write_frame(&json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "session_id": state.session_id,
            "result": "Connection error: ECONNRESET"
        }));
        return;
    }

    // An ordinary 429, which is not a usage limit.
    if prompt_text.contains("trigger_plain_rate_limit") {
        let err_msg = "API Error: 429 rate_limit_error: This request would exceed the rate limit for your organization";
        send_assistant_text(&state.session_id, err_msg);
        write_frame(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "session_id": state.session_id,
            "result": err_msg
        }));
        return;
    }

    if prompt_text.contains("trigger_malformed") {
        write_raw_line("{not valid json");
        write_frame(&json!({
            "type": "future_unknown_frame",
            "foo": 123
        }));
        send_stream_block_start_text(&state.session_id, 0);
        send_stream_text_delta(&state.session_id, 0, "recovered");
        send_stream_block_stop(&state.session_id, 0);
        send_assistant_text(&state.session_id, "recovered");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_unknown_control") {
        write_frame(&json!({
            "type": "control_request",
            "request_id": "req-unk-1",
            "request": {
                "subtype": "future_hook_callback",
                "data": { "x": 1 }
            }
        }));
        let (resp_opt, interrupted) =
            wait_for_control_response_or_interrupt(rx, "req-unk-1", Duration::from_secs(5), state);
        if interrupted {
            send_result_interrupted(&state.session_id);
            return;
        }
        let is_error_resp = resp_opt.is_some_and(|resp| {
            resp.pointer("/response/subtype").and_then(Value::as_str) == Some("error")
        });
        if is_error_resp {
            send_assistant_text(&state.session_id, "unknown_control_handled");
            send_result_success(&state.session_id);
        } else {
            send_assistant_text(&state.session_id, "unknown_control_unexpected");
            write_frame(&json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "session_id": state.session_id,
                "result": "unknown_control_unexpected"
            }));
        }
        return;
    }

    if prompt_text.contains("trigger_resume_return") {
        // A long-idle session resuming: the CLI asks whether to compact first, but only
        // when the client declared it can show the dialog.
        if !state
            .dialog_kinds
            .iter()
            .any(|kind| kind == "resume_return")
        {
            send_assistant_text(&state.session_id, "resume_return:undeclared");
            send_result_success(&state.session_id);
            return;
        }
        write_frame(&json!({
            "type": "control_request",
            "request_id": "dialog-1",
            "request": {
                "subtype": "request_user_dialog",
                "dialog_kind": "resume_return",
                "payload": { "sessionAgeMinutes": 134.6, "estimatedTokens": 312000 }
            }
        }));
        let (resp_opt, interrupted) =
            wait_for_control_response_or_interrupt(rx, "dialog-1", Duration::from_secs(10), state);
        if interrupted {
            send_result_interrupted(&state.session_id);
            return;
        }
        let response = match resp_opt.and_then(|resp| resp.pointer("/response/response").cloned()) {
            Some(response) => response,
            None => Value::Null,
        };
        let field = |key: &str| match response.get(key).and_then(Value::as_str) {
            Some(value) => value.to_string(),
            None => "none".to_string(),
        };
        send_assistant_text(
            &state.session_id,
            &format!("resume_return:{}:{}", field("behavior"), field("result")),
        );
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_ask_user_question") {
        let input = json!({
            "questions": [
                {
                    "question": "Which database should we use?",
                    "header": "Database",
                    "multiSelect": false,
                    "options": [
                        { "label": "Postgres", "description": "Relational database" },
                        { "label": "SQLite", "description": "Embedded database" }
                    ]
                }
            ]
        });
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [
                    {
                        "type": "tool_use",
                        "id": "toolu_ask_1",
                        "name": "AskUserQuestion",
                        "input": input
                    }
                ]
            }
        }));
        write_frame(&json!({
            "type": "control_request",
            "request_id": "ask-1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "input": input,
                "tool_use_id": "toolu_ask_1"
            }
        }));
        let (resp_opt, interrupted) =
            wait_for_control_response_or_interrupt(rx, "ask-1", Duration::from_secs(10), state);
        if interrupted {
            send_result_interrupted(&state.session_id);
            return;
        }
        let Some(resp) = resp_opt else {
            send_result_interrupted(&state.session_id);
            return;
        };
        let behavior = resp
            .pointer("/response/response/behavior")
            .and_then(Value::as_str);
        let deny_interrupt = resp
            .pointer("/response/response/interrupt")
            .and_then(Value::as_bool)
            == Some(true);
        if behavior == Some("allow") {
            let answers = match resp
                .pointer("/response/response/updatedInput/answers")
                .cloned()
            {
                Some(val) => val,
                None => Value::Null,
            };
            write_frame(&json!({
                "type": "user",
                "session_id": state.session_id,
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_ask_1",
                            "content": "answered"
                        }
                    ]
                }
            }));
            send_assistant_text(&state.session_id, &format!("ask_user_answers:{answers}"));
            send_result_success(&state.session_id);
        } else if behavior == Some("deny") && deny_interrupt {
            send_result_interrupted(&state.session_id);
        } else {
            send_assistant_text(&state.session_id, "ask_user_denied");
            send_result_success(&state.session_id);
        }
        return;
    }

    if prompt_text.contains("trigger_tool_images") {
        // An MCP screenshot: text, a PNG, an SVG the daemon must refuse, and a PNG nested in
        // an inner content array.
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [
                    {
                        "type": "tool_use",
                        "id": "toolu_img_1",
                        "name": "mcp__playwright__browser_take_screenshot",
                        "input": { "filename": "home.png" }
                    }
                ]
            }
        }));
        write_frame(&json!({
            "type": "user",
            "session_id": state.session_id,
            "message": {
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "toolu_img_1",
                        "content": [
                            { "type": "text", "text": "Took a screenshot" },
                            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": TINY_PNG_BASE64 } },
                            { "type": "image", "source": { "type": "base64", "media_type": "image/svg+xml", "data": "PHN2Zy8+" } },
                            { "content": [
                                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": TINY_PNG_BASE64 } }
                            ] }
                        ]
                    }
                ]
            }
        }));
        send_assistant_text(&state.session_id, "images_shown");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_permission") {
        let (tool_name, input) = permission_request_for_prompt(&prompt_text);
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [
                    {
                        "type": "tool_use",
                        "id": "toolu_1",
                        "name": tool_name,
                        "input": input
                    }
                ]
            }
        }));
        write_frame(&json!({
            "type": "control_request",
            "request_id": "perm-1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": tool_name,
                "input": input,
                "tool_use_id": "toolu_1"
            }
        }));
        let (resp_opt, interrupted) =
            wait_for_control_response_or_interrupt(rx, "perm-1", Duration::from_secs(10), state);
        if interrupted {
            send_result_interrupted(&state.session_id);
            return;
        }
        let Some(resp) = resp_opt else {
            send_result_interrupted(&state.session_id);
            return;
        };
        let behavior = resp
            .pointer("/response/response/behavior")
            .and_then(Value::as_str);
        let deny_interrupt = resp
            .pointer("/response/response/interrupt")
            .and_then(Value::as_bool)
            == Some(true);

        if behavior == Some("allow") {
            write_frame(&json!({
                "type": "user",
                "session_id": state.session_id,
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_1",
                            "content": "ok"
                        }
                    ]
                }
            }));
            send_assistant_text(&state.session_id, "permission_allowed");
            send_result_success(&state.session_id);
        } else if behavior == Some("deny") && deny_interrupt {
            send_result_interrupted(&state.session_id);
        } else {
            write_frame(&json!({
                "type": "user",
                "session_id": state.session_id,
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_1",
                            "is_error": true,
                            "content": "denied"
                        }
                    ]
                }
            }));
            send_assistant_text(&state.session_id, "permission_denied");
            send_result_success(&state.session_id);
        }
        return;
    }

    if prompt_text.contains("trigger_mid_turn") {
        send_stream_block_start_text(&state.session_id, 0);
        send_stream_text_delta(&state.session_id, 0, "chunk1 ");

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                send_stream_block_stop(&state.session_id, 0);
                send_assistant_text(&state.session_id, "chunk1 mid_turn_timeout");
                send_result_success(&state.session_id);
                return;
            };
            match rx.recv_timeout(remaining) {
                Ok(next_msg) => {
                    if let Some((req_id, subtype, request)) = control_request_info(&next_msg) {
                        if subtype == "interrupt" {
                            send_control_success(req_id, json!({}));
                            send_result_interrupted(&state.session_id);
                            return;
                        }
                        state.handle_control_request(req_id, subtype, request);
                        continue;
                    }
                    if next_msg.get("type").and_then(Value::as_str) == Some("user") {
                        if state.replay_user_messages {
                            let message_payload = match next_msg.get("message") {
                                Some(inner) => inner.clone(),
                                None => Value::Null,
                            };
                            write_frame(&json!({
                                "type": "user",
                                "isReplay": true,
                                "session_id": state.session_id,
                                "message": message_payload
                            }));
                        }
                        let second_text = extract_user_text(&next_msg);
                        let reply = format!("mid_turn_ok:{second_text}");
                        send_stream_text_delta(&state.session_id, 0, &reply);
                        send_stream_block_stop(&state.session_id, 0);
                        send_assistant_text(&state.session_id, &reply);
                        send_result_success(&state.session_id);
                        return;
                    }
                }
                Err(_) => {
                    send_stream_block_stop(&state.session_id, 0);
                    send_assistant_text(&state.session_id, "chunk1 mid_turn_timeout");
                    send_result_success(&state.session_id);
                    return;
                }
            }
        }
    }

    if prompt_text.contains("trigger_slow") {
        send_stream_block_start_thinking(&state.session_id, 0);
        send_stream_thinking_delta(&state.session_id, 0, "thinking...");
        send_stream_block_stop(&state.session_id, 0);
        send_stream_block_start_text(&state.session_id, 1);
        send_stream_text_delta(&state.session_id, 1, "working...");

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                send_stream_block_stop(&state.session_id, 1);
                send_assistant_text(&state.session_id, "slow_done");
                send_result_success(&state.session_id);
                return;
            };
            match rx.recv_timeout(remaining) {
                Ok(next_msg) => {
                    if let Some((req_id, subtype, request)) = control_request_info(&next_msg) {
                        if subtype == "interrupt" {
                            send_control_success(req_id, json!({}));
                            send_result_interrupted(&state.session_id);
                            return;
                        }
                        state.handle_control_request(req_id, subtype, request);
                    }
                }
                Err(_) => {
                    send_stream_block_stop(&state.session_id, 1);
                    send_assistant_text(&state.session_id, "slow_done");
                    send_result_success(&state.session_id);
                    return;
                }
            }
        }
    }

    if prompt_text.contains("trigger_stray_after_result") {
        // A plain turn with no background work, then a stray assistant frame after `result`
        // that no further `result` closes.
        send_assistant_text(&state.session_id, "plain answer");
        send_result_success(&state.session_id);
        send_assistant_text(&state.session_id, "stray after result");
        return;
    }

    if prompt_text.contains("trigger_background_wake") {
        // The turn starts a background command and settles while it still runs.
        write_frame(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "bg-wake-1",
            "tool_use_id": "toolu_bg_wake",
            "task_type": "local_bash",
            "description": "Wait in the background"
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [{
                "task_id": "bg-wake-1",
                "task_type": "local_bash",
                "description": "Wait in the background",
                "command": "sleep 1"
            }]
        }));
        send_assistant_text(&state.session_id, "waiting on background");
        send_result_success(&state.session_id);

        // The command finishes after the turn; the CLI wakes itself and streams a new turn.
        write_frame(&json!({
            "type": "system",
            "subtype": "task_notification",
            "task_id": "bg-wake-1",
            "status": "completed",
            "summary": "Wait in the background finished"
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": []
        }));
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_bg_wake_check",
                    "name": "Bash",
                    "input": {
                        "command": "echo woke",
                        "description": "Check the wake result"
                    }
                }]
            }
        }));
        write_frame(&json!({
            "type": "user",
            "session_id": state.session_id,
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_bg_wake_check",
                    "content": "woke"
                }]
            }
        }));
        send_assistant_text(&state.session_id, "woke after background task");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_unfinished_tool") {
        // The turn ends while a tool call it started never got a result.
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_unfinished",
                    "name": "Bash",
                    "input": { "command": "npm test", "description": "Run the tests" }
                }]
            }
        }));
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_background_notification_only") {
        // A background command that ends with a `task_notification` and no follow-up
        // `background_tasks_changed`, which the real CLI sometimes does.
        write_frame(&json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [{
                "task_id": "bg-notify-1",
                "task_type": "local_bash",
                "description": "Run the tests",
                "command": "npm test"
            }]
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "task_notification",
            "task_id": "bg-notify-1",
            "status": "completed",
            "summary": "Run the tests finished"
        }));
        send_assistant_text(&state.session_id, "tests done");
        send_result_success(&state.session_id);
        return;
    }

    if prompt_text.contains("trigger_foreground_subagent_with_stray") {
        // A foreground subagent emits `task_started` without `background_tasks_changed` or
        // `task_notification`. Any stray frame after the turn's `result` must not open an
        // unclosed continuation turn.
        write_frame(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "fg-sub-1",
            "tool_use_id": "toolu_fg_sub",
            "task_type": "local_agent",
            "description": "Inspect files"
        }));
        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_fg_sub",
                    "name": "Agent",
                    "input": { "description": "Inspect files", "prompt": "Inspect files" }
                }]
            }
        }));
        write_frame(&json!({
            "type": "user",
            "session_id": state.session_id,
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_fg_sub",
                    "content": "subagent finished"
                }]
            }
        }));
        send_assistant_text(&state.session_id, "done with subagent");
        send_result_success(&state.session_id);
        send_assistant_text(&state.session_id, "stray after foreground subagent");
        return;
    }

    if prompt_text.contains("trigger_background_subagent_frames_while_idle") {
        // The main turn launches a background subagent and finishes. While the main thread is
        // idle, subagent frames (`parent_tool_use_id`) arrive before the subagent finishes; those
        // frames must not open an unclosed continuation turn on the main thread.
        write_frame(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "bg-sub-1",
            "tool_use_id": "toolu_bg_sub",
            "task_type": "local_agent",
            "description": "Background helper"
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [{
                "task_id": "bg-sub-1",
                "task_type": "local_agent",
                "description": "Background helper"
            }]
        }));
        send_assistant_text(&state.session_id, "kicked off subagent");
        send_result_success(&state.session_id);

        write_frame(&json!({
            "type": "assistant",
            "session_id": state.session_id,
            "parent_tool_use_id": "toolu_bg_sub",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_bg_sub_read",
                    "name": "Read",
                    "input": { "file_path": "/tmp/example.txt" }
                }]
            }
        }));
        write_frame(&json!({
            "type": "user",
            "session_id": state.session_id,
            "parent_tool_use_id": "toolu_bg_sub",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_bg_sub_read",
                    "content": "file contents"
                }]
            }
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "task_notification",
            "task_id": "bg-sub-1",
            "status": "completed",
            "summary": "Background helper finished"
        }));
        write_frame(&json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": []
        }));
        return;
    }

    if prompt_text.contains("report_args") {
        let report = json!({
            "session_id": state.session_id,
            "model": state.model,
            "effort": state.effort,
            "resume": state.resume,
            "fork_session": state.fork_session,
            "permission_mode": state.permission_mode,
            "permission_prompt_tool": state.permission_prompt_tool,
            "mcp_config": state.mcp_config,
            "note_seen": format!("note_seen:{}", state.has_system_note)
        });
        send_assistant_text(&state.session_id, &report.to_string());
        send_result_success(&state.session_id);
        return;
    }

    // `kingscode_tool:<tool>:<json arguments>` calls KingsCode's MCP server the way Claude Code
    // would (read the `--mcp-config` file, POST `tools/call`) and replies with the raw answer.
    if let Some((_, tail)) = prompt_text.split_once("kingscode_tool:")
        && let Some((tool, arguments)) = tail.split_once(':')
    {
        let reply = call_kingscode_tool(state.mcp_config.as_deref(), tool, arguments);
        send_assistant_text(&state.session_id, &reply);
        send_result_success(&state.session_id);
        return;
    }

    // Default normal turn: thinking + text stream events, final assistant message, and result.
    let reply = format!("fake-claude: {prompt_text}");
    send_stream_block_start_thinking(&state.session_id, 0);
    send_stream_thinking_delta(&state.session_id, 0, "Analyzing request...");
    send_stream_block_stop(&state.session_id, 0);
    send_stream_block_start_text(&state.session_id, 1);
    send_stream_text_delta(&state.session_id, 1, &reply);
    send_stream_block_stop(&state.session_id, 1);
    send_assistant_text(&state.session_id, &reply);
    send_result_success(&state.session_id);
}

/// Calls `tool` on the MCP server named in `config_path` and returns `"<status> <body>"`.
fn call_kingscode_tool(config_path: Option<&str>, tool: &str, arguments: &str) -> String {
    let Some(config_path) = config_path else {
        return "no --mcp-config".to_string();
    };
    let Ok(text) = std::fs::read_to_string(config_path) else {
        return "unreadable mcp config".to_string();
    };
    let Ok(config) = serde_json::from_str::<Value>(&text) else {
        return "invalid mcp config".to_string();
    };
    let server = config.pointer("/mcpServers/kingscode");
    let url = server
        .and_then(|server| server.get("url"))
        .and_then(Value::as_str);
    let auth = server
        .and_then(|server| server.pointer("/headers/Authorization"))
        .and_then(Value::as_str);
    let (Some(url), Some(auth)) = (url, auth) else {
        return "mcp config has no kingscode server".to_string();
    };
    kingscode_test_fixtures::call_mcp_tool(url, auth, tool, arguments)
}

fn main() {
    if std::path::Path::new(".fake-deny-cwd").exists() {
        eprintln!(
            "Can't read the current directory (EPERM). Start Claude Code from a different directory."
        );
        eprintln!("private stderr detail");
        std::process::exit(1);
    }
    let opts = parse_cli_options();
    let signed_out = is_signed_out();

    if opts.show_version {
        let version = match std::env::var("FAKE_CLAUDE_VERSION") {
            Ok(val) if !val.trim().is_empty() => val,
            _ => "2.1.332 (Claude Code)".to_string(),
        };
        println!("{version}");
        return;
    }

    if let Some(ref auth_cmd) = opts.auth_subcommand {
        match auth_cmd.as_str() {
            "status" => {
                let logged_in = !signed_out;
                let payload = json!({
                    "loggedIn": logged_in,
                    "authMethod": "claude.ai",
                    "apiProvider": "firstParty",
                    "email": "dev@kingscode.test",
                    "subscriptionType": "max",
                    "planTier": "default_claude_max_20x"
                });
                println!("{payload}");
                if !logged_in {
                    process::exit(1);
                }
                return;
            }
            "logout" => {
                println!("Logged out");
                return;
            }
            "login" => {
                println!(
                    "Open this URL in your browser: https://claude.ai/oauth/authorize?code=fake"
                );
                return;
            }
            _ => {
                eprintln!("Unknown auth subcommand: {auth_cmd}");
                process::exit(2);
            }
        }
    }

    let pid = process::id();
    let session_id = match (&opts.resume, opts.fork_session) {
        (Some(id), false) => id.clone(),
        (Some(id), true) => format!("forked-{id}-{pid}"),
        (None, true) => format!("claude-sess-fork-{pid}"),
        (None, false) => format!("claude-sess-{pid}"),
    };
    let initial_model = match opts.model {
        Some(model) => model,
        None => "default".to_string(),
    };
    let initial_permission_mode = match opts.permission_mode {
        Some(mode) => mode,
        None => "default".to_string(),
    };

    let mut state = SessionState {
        session_id,
        model: initial_model,
        effort: opts.effort,
        resume: opts.resume,
        fork_session: opts.fork_session,
        replay_user_messages: opts.replay_user_messages,
        permission_mode: initial_permission_mode,
        permission_prompt_tool: opts.permission_prompt_tool,
        has_system_note: opts.has_system_note,
        mcp_config: opts.mcp_config,
        emitted_init: false,
        signed_out,
        transient_result_failed: false,
        dialog_kinds: Vec::new(),
    };

    if let Some(ms) = opts.startup_delay_ms {
        thread::sleep(Duration::from_millis(ms));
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

    while let Ok(msg) = rx.recv() {
        if let Some((req_id, subtype, request)) = control_request_info(&msg) {
            state.handle_control_request(req_id, subtype, request);
            continue;
        }
        if msg.get("type").and_then(Value::as_str) == Some("user") {
            handle_user_turn(&msg, &rx, &mut state);
            if opts.print_mode && !state.replay_user_messages {
                // In `-p --output-format stream-json --input-format stream-json`,
                // continue reading stdin until EOF so multi-turn sessions work cleanly.
            }
        }
    }
}
