//! Preview browser MCP tools (`preview_*`, `t3_preview_close`).
//!
//! Exposes the daemon-hosted headless Chromium browser to every agent session, scoped strictly
//! to the calling session's thread (`ctx.session.thread_id`), with ownership/control handoff
//! matching T3Code's `packages/contracts/src/previewAutomation.ts`.

use std::sync::Arc;

use kingscode_browser::{
    BrowserError, BrowserTab, OpenTabOptions, PreviewNavStatus, PreviewViewportSetting,
    TabControlOwner, normalize_environment_port_url, normalize_preview_url, preset_dimensions,
};
use serde_json::{Value, json};

use super::{ToolContext, ToolImage, ToolResult, ToolSpec, optional_text};

const MAX_URL_CHARS: usize = 2_048;
const MAX_LOCATOR_CHARS: usize = 2_048;
const MAX_TEXT_CHARS: usize = 32_000;
const MAX_EVAL_CHARS: usize = 64_000;
const MAX_PATH_CHARS: usize = 2_048;

fn caller_id(ctx: &ToolContext) -> String {
    format!("{}:{}", ctx.session.thread_id, ctx.session.agent_id)
}

fn map_err(err: BrowserError) -> ToolResult {
    ToolResult::Err(err.to_string())
}

fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) => Ok(Some(v)),
            None => Err(format!("`{key}` must be a positive integer")),
        },
        Some(_) => Err(format!("`{key}` must be a positive integer")),
    }
}

fn optional_f64(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() => Ok(Some(v)),
            _ => Err(format!("`{key}` must be a finite number")),
        },
        Some(_) => Err(format!("`{key}` must be a finite number")),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

fn optional_string_array(args: &Value, key: &str, max_len: usize) -> Result<Vec<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => {
            if arr.len() > max_len {
                return Err(format!("`{key}` has more than {max_len} items"));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err(format!("`{key}` items must be strings")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("`{key}` must be an array of strings")),
    }
}

fn parse_modifiers(args: &Value) -> Result<i32, String> {
    let list = match optional_string_array(args, "modifiers", 8) {
        Ok(v) => v,
        Err(err) => return Err(err),
    };
    let mut mask = 0i32;
    for raw in list {
        match raw.to_ascii_lowercase().as_str() {
            "alt" => mask |= 1,
            "control" | "ctrl" => mask |= 2,
            "meta" | "cmd" | "command" => mask |= 4,
            "shift" => mask |= 8,
            other => {
                return Err(format!(
                    "Unknown modifier `{other}`: expected Alt, Control, Meta, or Shift"
                ));
            }
        }
    }
    Ok(mask)
}

fn resolve_target_spec(args: &Value) -> Result<Option<String>, String> {
    let locator = match optional_text(args, "locator", MAX_LOCATOR_CHARS) {
        Ok(v) => v,
        Err(err) => return Err(err),
    };
    let selector = match optional_text(args, "selector", MAX_LOCATOR_CHARS) {
        Ok(v) => v,
        Err(err) => return Err(err),
    };
    match (locator, selector) {
        (Some(_), Some(_)) => Err("Provide at most one of `locator` or `selector`.".to_string()),
        (Some(loc), None) => Ok(Some(loc)),
        (None, Some(sel)) => Ok(Some(sel)),
        (None, None) => Ok(None),
    }
}

fn resolve_point(args: &Value) -> Result<Option<(f64, f64)>, String> {
    let x = match optional_f64(args, "x") {
        Ok(v) => v,
        Err(err) => return Err(err),
    };
    let y = match optional_f64(args, "y") {
        Ok(v) => v,
        Err(err) => return Err(err),
    };
    match (x, y) {
        (Some(xv), Some(yv)) => Ok(Some((xv, yv))),
        (None, None) => Ok(None),
        _ => Err("Provide both `x` and `y` coordinates together.".to_string()),
    }
}

fn build_status_json(ctx: &ToolContext, selected_tab: Option<&Arc<BrowserTab>>) -> Value {
    let caller = caller_id(ctx);
    let all_tabs = ctx.state.browser.thread_tabs(&ctx.session.thread_id);
    let (profiles, default_profile_id) = ctx.state.browser.profiles();

    let tabs_json: Vec<Value> = all_tabs
        .iter()
        .map(|tab| {
            let snap = tab.snapshot();
            let (owner, _, auto_owner, _, _) = tab.control_state();
            let owned_by_caller =
                owner == TabControlOwner::Agent && auto_owner.as_deref() == Some(caller.as_str());
            let mut obj = json!({
                "tabId": tab.tab_id,
                "url": snap.nav_status.url(),
                "owner": owner.as_str(),
                "ownedByCaller": owned_by_caller,
                "visible": tab.is_visible(),
                "profileId": tab.profile_id,
            });
            if let Some(opener) = &tab.opener_tab_id
                && let Some(map) = obj.as_object_mut()
            {
                map.insert("openerTabId".to_string(), json!(opener));
            }
            obj
        })
        .collect();

    let focus_tab = match selected_tab {
        Some(t) => Some(Arc::clone(t)),
        None => {
            if all_tabs.len() == 1 {
                all_tabs.first().cloned()
            } else {
                all_tabs
                    .iter()
                    .find(|t| {
                        let (_, _, auto_owner, _, _) = t.control_state();
                        auto_owner.as_deref() == Some(caller.as_str())
                    })
                    .cloned()
                    .or_else(|| all_tabs.first().cloned())
            }
        }
    };

    if let Some(tab) = focus_tab {
        let snap = tab.snapshot();
        let (owner, _, auto_owner, generation, dialog) = tab.control_state();
        let owned_by_caller =
            owner == TabControlOwner::Agent && auto_owner.as_deref() == Some(caller.as_str());
        let load_error = match &snap.nav_status {
            PreviewNavStatus::LoadFailed {
                url,
                code,
                description,
                ..
            } => Some(json!({ "url": url, "code": code, "description": description })),
            _ => None,
        };
        let file_chooser = tab
            .active_file_chooser()
            .map(|fc| json!({ "multiple": fc.multiple, "accept": fc.accept }));
        let downloads: Vec<Value> = tab
            .downloads()
            .into_iter()
            .map(|d| {
                json!({
                    "fileName": d.file_name,
                    "path": d.path,
                    "sizeBytes": d.size_bytes,
                    "url": d.url,
                    "completedAt": d.completed_at,
                })
            })
            .collect();
        let mut out = json!({
            "available": true,
            "visible": tab.is_visible(),
            "tabId": tab.tab_id,
            "url": snap.nav_status.url(),
            "title": snap.nav_status.title(),
            "loading": snap.nav_status.is_loading(),
            "control": {
                "owner": owner.as_str(),
                "ownedByCaller": owned_by_caller,
                "generation": generation,
            },
            "dialog": dialog,
            "viewportSetting": tab.viewport_setting(),
            "viewport": tab.rendered_viewport(),
            "fileChooser": file_chooser,
            "downloads": downloads,
            "tabs": tabs_json,
            "profiles": profiles,
            "defaultProfileId": default_profile_id,
        });
        if let Some(err_val) = load_error
            && let Some(map) = out.as_object_mut()
        {
            map.insert("loadError".to_string(), err_val);
        }
        out
    } else {
        json!({
            "available": true,
            "visible": false,
            "tabId": Value::Null,
            "url": Value::Null,
            "title": Value::Null,
            "loading": false,
            "dialog": Value::Null,
            "fileChooser": Value::Null,
            "downloads": [],
            "tabs": tabs_json,
            "profiles": profiles,
            "defaultProfileId": default_profile_id,
        })
    }
}

/// All preview browser tool specifications exposed on KingsCode's MCP server.
pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "preview_status",
            description: "Inspect open preview browser tabs, current URL/title, control ownership, viewport, active JS dialogs, downloads, and available profiles for this thread.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string", "description": "Optional tab id to inspect." }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_open",
            description: "Open a preview browser tab for this thread (or reuse an existing one) and optionally navigate to a URL. Set `open: false` to keep the tab in the background.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string", "description": "Optional existing tab id to reuse and reveal." },
                    "url": { "type": "string", "description": "First page URL (http/https or bare host such as localhost:5173). Omit for a blank tab." },
                    "open": { "type": "boolean", "description": "Show the preview to the user. Default true. False for background only." },
                    "show": { "type": "boolean", "description": "Alias for `open`." },
                    "reuseExistingTab": { "type": "boolean", "description": "Reuse `tabId` or your current tab. Default true. False creates a new tab." },
                    "profileId": { "type": "string", "description": "Profile id or name from preview_status (e.g. default, incognito)." }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_navigate",
            description: "Navigate a preview browser tab to an http(s) URL or a local dev-server port (`target: { kind: \"environment-port\", port, path }`).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "url": { "type": "string", "description": "Website URL or bare host (e.g. localhost:5173)." },
                    "target": {
                        "type": "object",
                        "description": "Structured navigation target: { kind: \"url\", url } or { kind: \"environment-port\", port, protocol?, path? }."
                    },
                    "readiness": { "type": "string", "enum": ["load", "domContentLoaded", "none"], "description": "Default 'load'." },
                    "timeoutMs": { "type": "integer", "minimum": 1, "maximum": 60000 }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_snapshot",
            description: "Capture the current preview page's URL, title, visible text, pruned accessibility tree (with locators), console logs, network requests, action timeline, and a PNG screenshot.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "pixelsRequired": { "type": "boolean", "description": "Include a PNG screenshot image block. Default true." }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_act",
            description: "Interact with the preview page: click, type, hover, select, drag, upload, press, or scroll. Target elements using locators (role=button[name=\"...\"], text=..., label=..., placeholder=..., testid=...) or CSS selectors.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["click", "type", "hover", "select", "drag", "upload", "press", "scroll"] },
                    "tabId": { "type": "string" },
                    "locator": { "type": "string" },
                    "selector": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"] },
                    "clickCount": { "type": "integer", "minimum": 1, "maximum": 3 },
                    "text": { "type": "string" },
                    "clear": { "type": "boolean" },
                    "values": { "type": "array", "items": { "type": "string" } },
                    "source": { "type": "string" },
                    "target": { "type": "string" },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "key": { "type": "string" },
                    "modifiers": { "type": "array", "items": { "type": "string" } },
                    "deltaX": { "type": "number" },
                    "deltaY": { "type": "number" },
                    "timeoutMs": { "type": "integer", "minimum": 1, "maximum": 60000 }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_evaluate",
            description: "Evaluate a JavaScript expression in the preview page and return its JSON-serializable result.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "expression": { "type": "string", "description": "JavaScript expression to evaluate." },
                    "awaitPromise": { "type": "boolean", "description": "Await returned promises. Default true." }
                },
                "required": ["expression"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_wait_for",
            description: "Wait until a locator/selector becomes visible, specific text appears on the page, or the URL contains a substring.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "locator": { "type": "string" },
                    "selector": { "type": "string" },
                    "text": { "type": "string" },
                    "urlIncludes": { "type": "string" },
                    "timeoutMs": { "type": "integer", "minimum": 1, "maximum": 60000 }
                },
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_resize",
            description: "Resize the preview tab viewport (`fill`, `freeform` with width/height, or a device `preset` such as iphone-14-pro-max or ipad-air).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "mode": { "type": "string", "enum": ["fill", "freeform", "preset"] },
                    "preset": { "type": "string" },
                    "width": { "type": "integer", "minimum": 240, "maximum": 3840 },
                    "height": { "type": "integer", "minimum": 240, "maximum": 3840 },
                    "orientation": { "type": "string", "enum": ["portrait", "landscape"] }
                },
                "required": ["mode"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_set_appearance",
            description: "Emulate light, dark, or system color scheme (`prefers-color-scheme`) in the preview tab.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "colorScheme": { "type": "string", "enum": ["system", "light", "dark"] }
                },
                "required": ["colorScheme"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "preview_dialog",
            description: "Accept or dismiss an active JavaScript alert, confirm, prompt, or beforeunload dialog.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string" },
                    "accept": { "type": "boolean" },
                    "promptText": { "type": "string" }
                },
                "required": ["accept"],
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "t3_preview_close",
            description: "Close one preview browser tab (`tabId`) or all preview tabs belonging to this thread.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tabId": { "type": "string", "description": "Tab id to close. Omit to close all tabs in this thread." }
                },
                "additionalProperties": false
            }),
        },
    ]
}

pub(super) async fn preview_status(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let selected = match tab_id {
        Some(ref id) => match ctx.state.browser.get_tab(&ctx.session.thread_id, id) {
            Some(tab) => Some(tab),
            None => return ToolResult::Err(BrowserError::TabNotFound(id.clone()).to_string()),
        },
        None => None,
    };
    ToolResult::Ok(build_status_json(ctx, selected.as_ref()))
}

pub(super) async fn preview_open(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let url = match optional_text(args, "url", MAX_URL_CHARS) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let open_flag = match optional_bool(args, "open") {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let show_flag = match optional_bool(args, "show") {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let reveal = match open_flag.or(show_flag) {
        Some(b) => b,
        None => true,
    };
    let reuse = match optional_bool(args, "reuseExistingTab") {
        Ok(Some(b)) => b,
        Ok(None) => true,
        Err(err) => return ToolResult::Err(err),
    };
    if tab_id.is_some() && !reuse {
        return ToolResult::Err(
            "`tabId` cannot be combined with `reuseExistingTab: false`.".to_string(),
        );
    }
    let profile_id = match optional_text(args, "profileId", 64) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };

    let caller = caller_id(ctx);

    // Try reusing an existing tab if requested.
    if reuse {
        let existing = match tab_id.as_deref() {
            Some(id) => match ctx.state.browser.get_tab(&ctx.session.thread_id, id) {
                Some(t) => Some(t),
                None => {
                    return ToolResult::Err(BrowserError::TabNotFound(id.to_string()).to_string());
                }
            },
            None => ctx
                .state
                .browser
                .resolve_tab_for_agent(&ctx.session.thread_id, None, &caller)
                .ok(),
        };
        if let Some(tab) = existing {
            if let Err(err) = tab.claim_for_agent(&caller) {
                return map_err(err);
            }
            if reveal {
                tab.request_reveal(true, true);
            }
            if let Some(raw_url) = url.as_deref()
                && let Err(err) = tab.navigate(raw_url, "load", None).await
            {
                return map_err(err);
            }
            return ToolResult::Ok(build_status_json(ctx, Some(&tab)));
        }
    }

    match ctx
        .state
        .browser
        .open_tab(OpenTabOptions {
            thread_id: ctx.session.thread_id.clone(),
            url,
            viewport: PreviewViewportSetting::Fill {},
            color_scheme: "system".to_string(),
            zoom_factor: 1.0,
            profile_id,
            reveal,
            initial_owner: TabControlOwner::Agent,
            automation_owner: Some(caller),
        })
        .await
    {
        Ok((tab, _)) => ToolResult::Ok(build_status_json(ctx, Some(&tab))),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_navigate(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let raw_url = match optional_text(args, "url", MAX_URL_CHARS) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let target_obj = args.get("target").filter(|v| !v.is_null());
    let resolved_url = match (raw_url, target_obj) {
        (Some(_), Some(_)) => {
            return ToolResult::Err("Provide exactly one of `url` or `target`.".to_string());
        }
        (None, None) => {
            return ToolResult::Err("Provide exactly one of `url` or `target`.".to_string());
        }
        (Some(u), None) => match normalize_preview_url(&u) {
            Ok(n) => n,
            Err(err) => return ToolResult::Err(err.to_string()),
        },
        (None, Some(target)) => match target.get("kind").and_then(Value::as_str) {
            Some("url") => match target.get("url").and_then(Value::as_str) {
                Some(u) => match normalize_preview_url(u) {
                    Ok(n) => n,
                    Err(err) => return ToolResult::Err(err.to_string()),
                },
                None => {
                    return ToolResult::Err("`target.url` is required for kind `url`.".to_string());
                }
            },
            Some("environment-port") => {
                let port = match target.get("port").and_then(Value::as_u64) {
                    Some(p) if p > 0 && p <= 65_535 => p as u16,
                    _ => {
                        return ToolResult::Err(
                            "`target.port` must be an integer between 1 and 65535.".to_string(),
                        );
                    }
                };
                let protocol = target.get("protocol").and_then(Value::as_str);
                let path = target.get("path").and_then(Value::as_str);
                match normalize_environment_port_url(port, protocol, path) {
                    Ok(n) => n,
                    Err(err) => return ToolResult::Err(err.to_string()),
                }
            }
            _ => {
                return ToolResult::Err(
                    "`target.kind` must be `url` or `environment-port`.".to_string(),
                );
            }
        },
    };
    let readiness = match optional_text(args, "readiness", 32) {
        Ok(Some(r)) => r,
        Ok(None) => "load".to_string(),
        Err(err) => return ToolResult::Err(err),
    };
    let timeout_ms = match optional_u64(args, "timeoutMs") {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };

    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }
    match tab.navigate(&resolved_url, &readiness, timeout_ms).await {
        Ok(_) => ToolResult::Ok(build_status_json(ctx, Some(&tab))),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_snapshot(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let pixels_required = match optional_bool(args, "pixelsRequired") {
        Ok(Some(b)) => b,
        Ok(None) => true,
        Err(err) => return ToolResult::Err(err),
    };
    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };

    let snap = match tab.capture_snapshot(pixels_required).await {
        Ok(s) => s,
        Err(err) => return map_err(err),
    };

    let mut metadata = json!({
        "tabId": snap.tab_id,
        "url": snap.url,
        "title": snap.title,
        "loading": snap.loading,
        "visibleText": snap.visible_text,
        "accessibilityTree": snap.accessibility_tree,
        "consoleEntries": snap.console_entries,
        "networkEntries": snap.network_entries,
        "actionTimeline": snap.action_timeline,
        "screenshot": {
            "width": snap.screenshot.width,
            "height": snap.screenshot.height,
        },
    });
    if let Some(err_info) = snap.load_error
        && let Some(map) = metadata.as_object_mut()
    {
        map.insert("loadError".to_string(), json!(err_info));
    }

    if pixels_required && !snap.screenshot.data.is_empty() {
        ToolResult::OkWithImages {
            value: metadata,
            images: vec![ToolImage {
                mime_type: "image/png",
                data: snap.screenshot.data,
            }],
        }
    } else {
        ToolResult::Ok(metadata)
    }
}

pub(super) async fn preview_act(ctx: &ToolContext, args: &Value) -> ToolResult {
    let action = match optional_text(args, "action", 32) {
        Ok(Some(a)) => a,
        Ok(None) => return ToolResult::Err("`action` is required.".to_string()),
        Err(err) => return ToolResult::Err(err),
    };
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let timeout_ms = match optional_u64(args, "timeoutMs") {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };

    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }

    match action.as_str() {
        "click" => {
            let target = match resolve_target_spec(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let point = match resolve_point(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let button = match optional_text(args, "button", 16) {
                Ok(Some(b)) => b,
                Ok(None) => "left".to_string(),
                Err(err) => return ToolResult::Err(err),
            };
            let click_count = match optional_u64(args, "clickCount") {
                Ok(Some(n)) => n as i32,
                Ok(None) => 1,
                Err(err) => return ToolResult::Err(err),
            };
            match tab
                .act_click(target.as_deref(), point, &button, click_count, timeout_ms)
                .await
            {
                Ok((x, y)) => {
                    ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id, "x": x, "y": y }))
                }
                Err(err) => map_err(err),
            }
        }
        "hover" => {
            let target = match resolve_target_spec(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let point = match resolve_point(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            match tab.act_hover(target.as_deref(), point, timeout_ms).await {
                Ok((x, y)) => {
                    ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id, "x": x, "y": y }))
                }
                Err(err) => map_err(err),
            }
        }
        "type" => {
            let target = match resolve_target_spec(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let point = match resolve_point(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let text = match args.get("text").and_then(Value::as_str) {
                Some(t) if t.chars().count() <= MAX_TEXT_CHARS => t,
                Some(_) => {
                    return ToolResult::Err(format!("`text` exceeds {MAX_TEXT_CHARS} characters."));
                }
                None => {
                    return ToolResult::Err("`text` is required for `type` action.".to_string());
                }
            };
            let clear = match optional_bool(args, "clear") {
                Ok(Some(b)) => b,
                Ok(None) => false,
                Err(err) => return ToolResult::Err(err),
            };
            match tab
                .act_type(target.as_deref(), point, text, clear, timeout_ms)
                .await
            {
                Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
                Err(err) => map_err(err),
            }
        }
        "press" => {
            let key = match optional_text(args, "key", 64) {
                Ok(Some(k)) => k,
                Ok(None) => {
                    return ToolResult::Err("`key` is required for `press` action.".to_string());
                }
                Err(err) => return ToolResult::Err(err),
            };
            let modifiers = match parse_modifiers(args) {
                Ok(m) => m,
                Err(err) => return ToolResult::Err(err),
            };
            match tab.act_press(&key, modifiers).await {
                Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
                Err(err) => map_err(err),
            }
        }
        "select" => {
            let target = match resolve_target_spec(args) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    return ToolResult::Err(
                        "`select` requires `locator` or `selector`.".to_string(),
                    );
                }
                Err(err) => return ToolResult::Err(err),
            };
            let values = match optional_string_array(args, "values", 64) {
                Ok(v) if !v.is_empty() => v,
                Ok(_) => {
                    return ToolResult::Err(
                        "`values` must be a non-empty array of strings.".to_string(),
                    );
                }
                Err(err) => return ToolResult::Err(err),
            };
            match tab.act_select(&target, &values, timeout_ms).await {
                Ok(selected) => {
                    ToolResult::Ok(json!({ "tabId": tab.tab_id, "selected": selected }))
                }
                Err(err) => map_err(err),
            }
        }
        "drag" => {
            let source = match optional_text(args, "source", MAX_LOCATOR_CHARS) {
                Ok(Some(s)) => s,
                Ok(None) => {
                    return ToolResult::Err("`source` locator is required for `drag`.".to_string());
                }
                Err(err) => return ToolResult::Err(err),
            };
            let target = match optional_text(args, "target", MAX_LOCATOR_CHARS) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    return ToolResult::Err("`target` locator is required for `drag`.".to_string());
                }
                Err(err) => return ToolResult::Err(err),
            };
            match tab.act_drag(&source, &target, timeout_ms).await {
                Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
                Err(err) => map_err(err),
            }
        }
        "upload" => {
            let target = match resolve_target_spec(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let paths = match optional_string_array(args, "paths", 32) {
                Ok(p) if !p.is_empty() => p,
                Ok(_) => {
                    return ToolResult::Err(
                        "`paths` must be a non-empty array of file paths.".to_string(),
                    );
                }
                Err(err) => return ToolResult::Err(err),
            };
            for path in &paths {
                if path.chars().count() > MAX_PATH_CHARS {
                    return ToolResult::Err("Upload path is too long.".to_string());
                }
            }
            match tab.act_upload(target.as_deref(), &paths).await {
                Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
                Err(err) => map_err(err),
            }
        }
        "scroll" => {
            let target = match resolve_target_spec(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let point = match resolve_point(args) {
                Ok(v) => v,
                Err(err) => return ToolResult::Err(err),
            };
            let delta_x = match optional_f64(args, "deltaX") {
                Ok(Some(v)) => v,
                Ok(None) => 0.0,
                Err(err) => return ToolResult::Err(err),
            };
            let delta_y = match optional_f64(args, "deltaY") {
                Ok(Some(v)) => v,
                Ok(None) => 0.0,
                Err(err) => return ToolResult::Err(err),
            };
            match tab
                .act_scroll(target.as_deref(), point, delta_x, delta_y, timeout_ms)
                .await
            {
                Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
                Err(err) => map_err(err),
            }
        }
        other => ToolResult::Err(format!("Unsupported preview_act action `{other}`.")),
    }
}

pub(super) async fn preview_evaluate(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let expression = match optional_text(args, "expression", MAX_EVAL_CHARS) {
        Ok(Some(expr)) => expr,
        Ok(None) => return ToolResult::Err("`expression` is required.".to_string()),
        Err(err) => return ToolResult::Err(err),
    };
    let await_promise = match optional_bool(args, "awaitPromise") {
        Ok(Some(b)) => b,
        Ok(None) => true,
        Err(err) => return ToolResult::Err(err),
    };
    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }
    match tab.evaluate(&expression, await_promise).await {
        Ok(value) => ToolResult::Ok(json!({ "tabId": tab.tab_id, "value": value })),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_wait_for(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let target = match resolve_target_spec(args) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let text = match optional_text(args, "text", 1_024) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let url_includes = match optional_text(args, "urlIncludes", MAX_URL_CHARS) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let timeout_ms = match optional_u64(args, "timeoutMs") {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };

    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    match tab
        .wait_for(
            target.as_deref(),
            text.as_deref(),
            url_includes.as_deref(),
            timeout_ms,
        )
        .await
    {
        Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_resize(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let mode = match optional_text(args, "mode", 32) {
        Ok(Some(m)) => m,
        Ok(None) => {
            return ToolResult::Err("`mode` is required (fill, freeform, or preset).".to_string());
        }
        Err(err) => return ToolResult::Err(err),
    };
    let setting = match mode.as_str() {
        "fill" => PreviewViewportSetting::Fill {},
        "freeform" => {
            let width = match optional_u64(args, "width") {
                Ok(Some(w)) if (240..=3840).contains(&w) => w as u32,
                _ => return ToolResult::Err("`width` must be between 240 and 3840.".to_string()),
            };
            let height = match optional_u64(args, "height") {
                Ok(Some(h)) if (240..=3840).contains(&h) => h as u32,
                _ => return ToolResult::Err("`height` must be between 240 and 3840.".to_string()),
            };
            PreviewViewportSetting::Freeform { width, height }
        }
        "preset" => {
            let preset = match optional_text(args, "preset", 64) {
                Ok(Some(p)) => p,
                Ok(None) => {
                    return ToolResult::Err("`preset` is required for preset mode.".to_string());
                }
                Err(err) => return ToolResult::Err(err),
            };
            let orientation = match optional_text(args, "orientation", 16) {
                Ok(o) => o,
                Err(err) => return ToolResult::Err(err),
            };
            let Some((width, height)) = preset_dimensions(&preset, orientation.as_deref()) else {
                return ToolResult::Err(format!("Unknown viewport preset `{preset}`."));
            };
            PreviewViewportSetting::Preset {
                width,
                height,
                preset_id: preset,
            }
        }
        other => return ToolResult::Err(format!("Invalid resize mode `{other}`.")),
    };

    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }
    match tab.set_viewport(setting.clone()).await {
        Ok((_, viewport)) => ToolResult::Ok(json!({
            "tabId": tab.tab_id,
            "setting": setting,
            "viewport": viewport,
        })),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_set_appearance(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let color_scheme = match optional_text(args, "colorScheme", 16) {
        Ok(Some(c)) => c,
        Ok(None) => {
            return ToolResult::Err(
                "`colorScheme` is required (system, light, or dark).".to_string(),
            );
        }
        Err(err) => return ToolResult::Err(err),
    };
    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }
    match tab.set_color_scheme(&color_scheme).await {
        Ok(_) => ToolResult::Ok(json!({
            "tabId": tab.tab_id,
            "colorScheme": color_scheme,
        })),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_dialog(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let accept = match optional_bool(args, "accept") {
        Ok(Some(b)) => b,
        Ok(None) => return ToolResult::Err("`accept` is required.".to_string()),
        Err(err) => return ToolResult::Err(err),
    };
    let prompt_text = match optional_text(args, "promptText", 4_096) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    let caller = caller_id(ctx);
    let tab = match ctx.state.browser.resolve_tab_for_agent(
        &ctx.session.thread_id,
        tab_id.as_deref(),
        &caller,
    ) {
        Ok(t) => t,
        Err(err) => return map_err(err),
    };
    if let Err(err) = tab.claim_for_agent(&caller) {
        return map_err(err);
    }
    match tab.handle_dialog(accept, prompt_text.as_deref()).await {
        Ok(()) => ToolResult::Ok(json!({ "ok": true, "tabId": tab.tab_id })),
        Err(err) => map_err(err),
    }
}

pub(super) async fn preview_close(ctx: &ToolContext, args: &Value) -> ToolResult {
    let tab_id = match optional_text(args, "tabId", 128) {
        Ok(v) => v,
        Err(err) => return ToolResult::Err(err),
    };
    ctx.state
        .browser
        .close_tabs(&ctx.session.thread_id, tab_id.as_deref())
        .await;
    ToolResult::Ok(json!({ "closed": true }))
}
