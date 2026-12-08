//! WebSocket RPC handlers for the daemon-hosted server browser (`preview.*`).

use kingscode_browser::{
    BrowserError, BrowserProfileInfo, OpenTabOptions, PreviewViewportSetting, TabControlOwner,
};
use kingscode_protocol::{RpcError, ServerFrame};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use crate::DaemonState;
use crate::ws::{ConnectionSubscriptions, WsOutbound};

/// Topic name used on `ServerFrame::TopicEvent` for `preview.subscribe`.
pub const PREVIEW_EVENTS_TOPIC: &str = "preview_events";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewOpenParams {
    thread_id: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    viewport: Option<PreviewViewportSetting>,
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    color_scheme: Option<String>,
    #[serde(default)]
    zoom_factor: Option<f64>,
    #[serde(default)]
    reveal: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewListParams {
    thread_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewResizeParams {
    thread_id: String,
    tab_id: String,
    viewport: PreviewViewportSetting,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewAdjustParams {
    thread_id: String,
    tab_id: String,
    #[serde(default)]
    color_scheme: Option<String>,
    #[serde(default)]
    zoom_factor: Option<f64>,
    #[serde(default)]
    hard_reload: Option<bool>,
    #[serde(default)]
    clear: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewCloseParams {
    thread_id: String,
    #[serde(default)]
    tab_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewClearProfileParams {
    profile_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewReportProfilesParams {
    profiles: Vec<BrowserProfileInfo>,
    default_profile_id: String,
}

fn rpc_err(code: &str, message: impl Into<String>) -> RpcError {
    RpcError {
        code: code.to_string(),
        message: message.into(),
    }
}

fn map_browser_error(err: BrowserError) -> RpcError {
    match err {
        BrowserError::InvalidUrl(msg) | BrowserError::InvalidInput(msg) => {
            rpc_err("INVALID_PARAMS", msg)
        }
        BrowserError::TabNotFound(id) => {
            rpc_err("NOT_FOUND", format!("Preview tab `{id}` was not found."))
        }
        BrowserError::NoActiveTab => rpc_err("NOT_FOUND", err.to_string()),
        BrowserError::ControlConflict => rpc_err("CONFLICT", err.to_string()),
        BrowserError::TabLimitReached(_) => rpc_err("RESOURCE_EXHAUSTED", err.to_string()),
        BrowserError::Unavailable(msg) => rpc_err("UNAVAILABLE", msg),
        BrowserError::Timeout(msg) => rpc_err("TIMEOUT", msg),
        BrowserError::AmbiguousTab | BrowserError::ActionFailed(_) | BrowserError::Cdp(_) => {
            rpc_err("INTERNAL_ERROR", err.to_string())
        }
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    match serde_json::from_value(params) {
        Ok(parsed) => Ok(parsed),
        Err(err) => Err(rpc_err(
            "INVALID_PARAMS",
            format!("Invalid preview RPC params: {err}"),
        )),
    }
}

fn serialize_json<T: serde::Serialize>(value: T) -> Result<Value, RpcError> {
    match serde_json::to_value(value) {
        Ok(v) => Ok(v),
        Err(err) => Err(rpc_err(
            "INTERNAL_ERROR",
            format!("Failed to serialize preview response: {err}"),
        )),
    }
}

/// Dispatches all `preview.*` WebSocket RPC methods.
pub(crate) async fn dispatch_preview_rpc(
    state: &DaemonState,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    subs: &ConnectionSubscriptions,
    req_seq: u64,
) -> Result<Value, RpcError> {
    match method {
        "preview.open" => {
            let input: PreviewOpenParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            let viewport = match input.viewport {
                Some(v) => v,
                None => PreviewViewportSetting::Fill {},
            };
            let color_scheme = match input.color_scheme {
                Some(s) => s,
                None => "system".to_string(),
            };
            let zoom_factor = match input.zoom_factor {
                Some(z) => z,
                None => 1.0,
            };
            let reveal = match input.reveal {
                Some(r) => r,
                None => true,
            };
            match state
                .browser
                .open_tab(OpenTabOptions {
                    thread_id: input.thread_id,
                    url: input.url,
                    viewport,
                    color_scheme,
                    zoom_factor,
                    profile_id: input.profile_id,
                    reveal,
                    initial_owner: TabControlOwner::Unclaimed,
                    automation_owner: None,
                })
                .await
            {
                Ok((_, snapshot)) => serialize_json(snapshot),
                Err(err) => Err(map_browser_error(err)),
            }
        }
        "preview.list" => {
            let input: PreviewListParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            let listed = state.browser.list_tabs(&input.thread_id);
            serialize_json(listed)
        }
        "preview.resize" => {
            let input: PreviewResizeParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            match state
                .browser
                .resize_tab(&input.thread_id, &input.tab_id, input.viewport)
                .await
            {
                Ok(snapshot) => serialize_json(snapshot),
                Err(err) => Err(map_browser_error(err)),
            }
        }
        "preview.adjust" => {
            let input: PreviewAdjustParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            let hard_reload = match input.hard_reload {
                Some(flag) => flag,
                None => false,
            };
            match state
                .browser
                .adjust_tab(
                    &input.thread_id,
                    &input.tab_id,
                    input.color_scheme.as_deref(),
                    input.zoom_factor,
                    hard_reload,
                    input.clear.as_deref(),
                )
                .await
            {
                Ok(snapshot) => serialize_json(snapshot),
                Err(err) => Err(map_browser_error(err)),
            }
        }
        "preview.close" => {
            let input: PreviewCloseParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            state
                .browser
                .close_tabs(&input.thread_id, input.tab_id.as_deref())
                .await;
            Ok(json!({ "closed": true }))
        }
        "preview.clear_profile" => {
            let input: PreviewClearProfileParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            match state.browser.clear_profile(&input.profile_id).await {
                Ok(()) => Ok(json!({ "cleared": true })),
                Err(err) => Err(map_browser_error(err)),
            }
        }
        "preview.report_profiles" => {
            let input: PreviewReportProfilesParams = match parse_params(params) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            state
                .browser
                .report_profiles(input.profiles, input.default_profile_id);
            Ok(json!({ "ok": true }))
        }
        "preview.report_status" => {
            // Server-hosted tabs derive status directly from Chromium CDP events.
            Ok(json!({ "ok": true }))
        }
        "preview.subscribe" => {
            if let Some(tx_clone) = reply_tx.upgrade() {
                let mut rx = state.browser.subscribe_events();
                let handle = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(event) => {
                                if let Ok(payload) = serde_json::to_value(event)
                                    && tx_clone
                                        .send(WsOutbound::text(ServerFrame::TopicEvent {
                                            topic: PREVIEW_EVENTS_TOPIC.to_string(),
                                            payload,
                                        }))
                                        .await
                                        .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                subs.set_topic_task(PREVIEW_EVENTS_TOPIC, handle, req_seq);
            }
            Ok(json!({
                "subscribed": true,
                "serverEpoch": state.browser.server_epoch(),
            }))
        }
        "preview.unsubscribe" => {
            subs.remove_topic_task(PREVIEW_EVENTS_TOPIC, req_seq);
            Ok(json!({ "unsubscribed": true }))
        }
        _ => Err(rpc_err(
            "METHOD_NOT_FOUND",
            format!("Unknown preview RPC method: {method}"),
        )),
    }
}
