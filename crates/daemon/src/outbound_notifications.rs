//! Projects live daemon events into content-free alerts and Live Activity updates.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use kingscode_core::{CoreError, CoreStore};
use kingscode_protocol::{
    ApprovalStatus, DurableEvent, OutboundNotificationSettings, SECRET_SCHEMA_MARKER,
    ThreadEventRecord, ThreadStatus, UserInputStatus,
};
use reqwest::{Client, Response, StatusCode, Url, header::CONTENT_TYPE};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::ws::notification_url;

const GATEWAY_PATH: &str = "/v1/push";
const LIVE_ACTIVITY_PATH: &str = "/v1/live-activity";
const INBOX_LINK: &str = "kingscode:///";
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(2)];
const CONCURRENT_ALERTS: usize = 8;
const CONCURRENT_TOKENS: usize = 4;
const RECENT_ALERTS_CAPACITY: usize = 8_192;

#[derive(Clone, Copy)]
enum EventKind {
    ApprovalRequested,
    UserInputRequested,
    SecretRequested,
    TurnCompleted,
    TurnFailed,
    BotNotification,
}

impl EventKind {
    fn metadata(self) -> (&'static str, &'static str) {
        match self {
            Self::ApprovalRequested => ("approval_requested", "Approval needed"),
            Self::UserInputRequested => ("user_input_requested", "Input needed"),
            Self::SecretRequested => ("secret_requested", "Secret needed"),
            Self::TurnCompleted => ("turn_completed", "Run finished"),
            Self::TurnFailed => ("turn_failed", "Run failed"),
            Self::BotNotification => ("bot_notification", "Bot notification"),
        }
    }

    fn enabled(self, settings: &OutboundNotificationSettings) -> bool {
        match self {
            Self::ApprovalRequested => settings.approval_requested,
            Self::UserInputRequested => settings.user_input_requested,
            Self::SecretRequested => settings.secret_requested,
            Self::TurnCompleted => settings.turn_completed,
            Self::TurnFailed => settings.turn_failed,
            Self::BotNotification => settings.bot_notification,
        }
    }
}

struct Alert {
    kind: EventKind,
    thread_id: Option<String>,
    event_id: String,
}

impl Alert {
    fn from_thread_event(record: ThreadEventRecord) -> Option<Self> {
        let (kind, event_id) = match record.event {
            DurableEvent::PermissionRequested {
                approval_id,
                auto_resolved,
                ..
            } => {
                if auto_resolved == Some(true) {
                    return None;
                }
                (EventKind::ApprovalRequested, approval_id)
            }
            DurableEvent::UserInputRequested {
                request_id,
                requested_schema,
                ..
            } if requested_schema
                .get(SECRET_SCHEMA_MARKER)
                .is_some_and(serde_json::Value::is_object) =>
            {
                (EventKind::SecretRequested, request_id)
            }
            DurableEvent::UserInputRequested { request_id, .. } => {
                (EventKind::UserInputRequested, request_id)
            }
            DurableEvent::TurnCompleted { turn_id, .. } => (EventKind::TurnCompleted, turn_id),
            DurableEvent::TurnFailed { turn_id, .. } => (EventKind::TurnFailed, turn_id),
            _ => return None,
        };
        Some(Self {
            kind,
            thread_id: Some(record.thread_id),
            event_id,
        })
    }

    fn from_inbox(event: HubEvent) -> Option<Self> {
        match event {
            HubEvent::BotNotificationCreated {
                notification_id,
                thread_id,
            } => Some(Self {
                kind: EventKind::BotNotification,
                thread_id,
                event_id: notification_id,
            }),
            _ => None,
        }
    }

    fn collapse_id(&self, environment_id: &str) -> String {
        let (kind, _) = self.kind.metadata();
        // Length-prefix each value even for historical thread IDs supplied by custom clients.
        let mut digest = Sha256::new();
        let thread_id = match self.thread_id.as_deref() {
            Some(thread_id) => thread_id,
            None => "",
        };
        for value in [environment_id, kind, thread_id, &self.event_id] {
            digest.update(value.len().to_string());
            digest.update(b":");
            digest.update(value.as_bytes());
        }
        URL_SAFE_NO_PAD.encode(digest.finalize())
    }

    fn payload(&self, environment_id: &str, collapse_id: String) -> AlertPayload {
        let (event_kind, title) = self.kind.metadata();
        AlertPayload {
            title,
            deep_link: thread_link(environment_id, self.thread_id.as_deref()),
            event_kind,
            collapse_id,
        }
    }

    async fn still_needs_input(&self, state: &DaemonState) -> bool {
        match self.kind {
            EventKind::ApprovalRequested => matches!(
                state.store.get_approval(&self.event_id).await,
                Ok(approval) if approval.status == ApprovalStatus::Pending
            ),
            EventKind::UserInputRequested | EventKind::SecretRequested => matches!(
                state.store.get_user_input(&self.event_id).await,
                Ok(input) if input.status == UserInputStatus::Pending
            ),
            _ => true,
        }
    }
}

fn thread_link(environment_id: &str, thread_id: Option<&str>) -> String {
    // Custom clients may supply arbitrary thread IDs. Forward only the canonical identifiers
    // used by the app, and avoid putting a custom ID's text into a URL on someone else's server.
    let Some(thread_id) = thread_id else {
        return INBOX_LINK.to_string();
    };
    if [environment_id, thread_id]
        .into_iter()
        .all(|id| matches!(Uuid::parse_str(id), Ok(uuid) if uuid.to_string() == id))
    {
        format!("kingscode://thread/{environment_id}/{thread_id}")
    } else {
        INBOX_LINK.to_string()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AlertPayload {
    title: &'static str,
    deep_link: String,
    event_kind: &'static str,
    collapse_id: String,
}

#[derive(Default)]
struct RecentAlerts {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl RecentAlerts {
    fn remember(&mut self, collapse_id: &str) -> bool {
        if !self.ids.insert(collapse_id.to_string()) {
            return false;
        }
        self.order.push_back(collapse_id.to_string());
        if self.order.len() > RECENT_ALERTS_CAPACITY
            && let Some(oldest) = self.order.pop_front()
        {
            self.ids.remove(&oldest);
        }
        true
    }
}

/// Subscribes before other daemon services start, then delivers live events off the agent path.
pub(crate) fn spawn(state: &Arc<DaemonState>) -> JoinHandle<()> {
    let mut thread_events = state.store.bus().subscribe_notification_events();
    let activity_events = state.store.bus().subscribe_notification_events();
    let mut inbox_events = state.automation_hub.subscribe();
    let activity_state = Arc::downgrade(state);
    let state = Arc::downgrade(state);
    let alerts = async move {
        let mut recent = RecentAlerts::default();
        let mut deliveries = JoinSet::new();
        loop {
            let event = tokio::select! {
                event = thread_events.recv(), if deliveries.len() < CONCURRENT_ALERTS => {
                    event.map(Alert::from_thread_event)
                }
                event = inbox_events.recv(), if deliveries.len() < CONCURRENT_ALERTS => {
                    event.map(Alert::from_inbox)
                }
                _ = deliveries.join_next(), if !deliveries.is_empty() => continue,
            };
            let alert = match event {
                Ok(Some(alert)) => alert,
                Ok(None) => continue,
                Err(RecvError::Closed) => return,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        missed,
                        "outbound notifications fell behind the event stream"
                    );
                    continue;
                }
            };
            let Some(state) = state.upgrade() else {
                return;
            };
            let collapse_id = alert.collapse_id(&state.environment_id);
            if recent.remember(&collapse_id) {
                deliveries.spawn(deliver_alert(state, alert, collapse_id));
            }
        }
    };
    tokio::spawn(async move {
        // Activity updates and their retries finish in event order, independently of alerts.
        tokio::join!(
            alerts,
            deliver_live_activities(activity_state, activity_events)
        );
    })
}

async fn deliver_alert(state: Arc<DaemonState>, alert: Alert, collapse_id: String) {
    let settings = match state.store.get_settings().await {
        Ok(settings) => settings.outbound_notifications,
        Err(_) => {
            tracing::warn!("could not load outbound notification settings");
            return;
        }
    };
    if !alert.kind.enabled(&settings) {
        return;
    }
    let gateway = notification_url(&settings.gateway_url, true).map(|mut url| {
        url.set_path(GATEWAY_PATH);
        url
    });
    let webhook = notification_url(&settings.webhook_url, false);
    if gateway.is_none() && webhook.is_none() {
        return;
    }
    let Ok(client) = state.peer_links.client() else {
        tracing::warn!("outbound notifications HTTP transport is unavailable");
        return;
    };
    // An answer already recorded by a live client makes a queued request alert stale.
    if !alert.still_needs_input(&state).await {
        return;
    }
    let payload = alert.payload(&state.environment_id, collapse_id);
    tokio::join!(
        async {
            if let Some(gateway) = gateway {
                send_pushes(&state, client, &gateway, &payload).await;
            }
        },
        async {
            if let Some(webhook) = webhook {
                send_webhook(client, &webhook, &payload).await;
            }
        },
    );
}

#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Accepted,
    TokenUnregistered,
    Retry,
    Rejected,
}

fn classify_response(result: Result<Response, reqwest::Error>, is_gateway: bool) -> Delivery {
    match result {
        Ok(response) => classify_status(
            response.status(),
            is_gateway
                && response
                    .headers()
                    .get("X-KingsCode-Error")
                    .is_some_and(|value| value == "token_unregistered"),
        ),
        Err(error) if error.is_timeout() => Delivery::Retry,
        Err(_) => Delivery::Rejected,
    }
}

fn classify_status(status: StatusCode, is_unregistered: bool) -> Delivery {
    if status.is_success() {
        Delivery::Accepted
    } else if status == StatusCode::GONE && is_unregistered {
        Delivery::TokenUnregistered
    } else if status.is_server_error() {
        Delivery::Retry
    } else {
        Delivery::Rejected
    }
}

async fn with_retries<F: Future<Output = Delivery>>(mut send: impl FnMut() -> F) -> Delivery {
    for delay in RETRY_DELAYS {
        let result = send().await;
        if result != Delivery::Retry {
            return result;
        }
        tokio::time::sleep(delay).await;
    }
    send().await
}

async fn send_webhook(client: &Client, url: &Url, alert: &AlertPayload) {
    let result = with_retries(|| async {
        classify_response(
            client
                .post(url.clone())
                .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                .header("Title", alert.title)
                .header("Click", &alert.deep_link)
                .header("Tags", alert.event_kind)
                .body(alert.title)
                .timeout(HTTP_TIMEOUT)
                .send()
                .await,
            false,
        )
    })
    .await;
    if result != Delivery::Accepted {
        tracing::debug!("outbound notification webhook did not accept an alert");
    }
}

fn request_message(
    path: &str,
    origin: &str,
    timestamp: i64,
    request_id: Uuid,
    body: &[u8],
) -> String {
    let body_hash = URL_SAFE_NO_PAD.encode(Sha256::digest(body));
    format!("kingscode-push-v1\nPOST\n{path}\n{origin}\n{timestamp}\n{request_id}\n{body_hash}")
}

async fn send_gateway<F: Future<Output = Result<bool, CoreError>> + Send>(
    state: &DaemonState,
    client: &Client,
    url: &Url,
    body: &[u8],
    is_active: impl Fn() -> F + Send + Sync,
) -> Delivery {
    let origin = url.origin().ascii_serialization();
    let public_key = state.peer_identity.public_key();
    // A timeout can mean the gateway already delivered this push. Reuse the ID and body.
    let request_id = Uuid::new_v4();
    with_retries(|| async {
        match is_active().await {
            Ok(true) => {}
            Ok(false) => return Delivery::Rejected,
            Err(_) => {
                tracing::warn!("could not check notification registration");
                return Delivery::Rejected;
            }
        }
        let timestamp = crate::now_ms().div_euclid(1_000);
        let message = request_message(url.path(), &origin, timestamp, request_id, body);
        let signature = state.peer_identity.sign_push_request(message.as_bytes());
        classify_response(
            client
                .post(url.clone())
                .header(CONTENT_TYPE, "application/json")
                .header("X-KingsCode-Public-Key", &public_key)
                .header("X-KingsCode-Timestamp", timestamp.to_string())
                .header("X-KingsCode-Request-Id", request_id.to_string())
                .header("X-KingsCode-Signature", signature)
                .body(body.to_vec())
                .timeout(HTTP_TIMEOUT)
                .send()
                .await,
            true,
        )
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushPayload<'a> {
    platform: &'a str,
    device_token: &'a str,
    #[serde(flatten)]
    alert: &'a AlertPayload,
}

async fn send_pushes(state: &DaemonState, client: &Client, url: &Url, alert: &AlertPayload) {
    let registrations = match state.store.list_active_push_tokens(crate::now_ms()).await {
        Ok(registrations) => registrations,
        Err(_) => {
            tracing::warn!("could not load push token registrations");
            return;
        }
    };
    futures_util::stream::iter(registrations)
        .for_each_concurrent(CONCURRENT_TOKENS, |registration| async move {
            let body = match serde_json::to_vec(&PushPayload {
                platform: &registration.platform,
                device_token: &registration.token,
                alert,
            }) {
                Ok(body) => body,
                Err(_) => return,
            };
            let result = send_gateway(state, client, url, &body, || {
                state.store.is_active_push_token_registration(
                    &registration.id,
                    registration.generation,
                    crate::now_ms(),
                )
            })
            .await;
            match result {
                Delivery::Accepted => {}
                Delivery::TokenUnregistered => {
                    if state
                        .store
                        .remove_push_token_if_generation(&registration.id, registration.generation)
                        .await
                        .is_err()
                    {
                        tracing::warn!("could not remove an unregistered push token");
                    }
                }
                _ => tracing::debug!("push gateway did not accept an alert"),
            }
        })
        .await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveActivityStatus {
    Running,
    NeedsAction,
    Completed,
    Failed,
}

impl LiveActivityStatus {
    fn from_event(event: &DurableEvent) -> Option<(Self, Option<&str>)> {
        match event {
            DurableEvent::TurnStarted { turn_id, .. } => Some((Self::Running, Some(turn_id))),
            DurableEvent::PermissionRequested {
                turn_id,
                auto_resolved,
                ..
            } if *auto_resolved != Some(true) => Some((Self::NeedsAction, turn_id.as_deref())),
            DurableEvent::UserInputRequested { turn_id, .. } => {
                Some((Self::NeedsAction, turn_id.as_deref()))
            }
            DurableEvent::PermissionResolved {
                turn_id,
                status: ApprovalStatus::Approved | ApprovalStatus::Denied,
                ..
            }
            | DurableEvent::UserInputResolved {
                turn_id,
                status: UserInputStatus::Answered | UserInputStatus::Declined,
                ..
            } => Some((Self::Running, turn_id.as_deref())),
            DurableEvent::ThreadStatusChanged {
                status: ThreadStatus::Running,
                ..
            } => Some((Self::Running, None)),
            DurableEvent::TurnCompleted { turn_id, .. } => Some((Self::Completed, Some(turn_id))),
            DurableEvent::TurnFailed { turn_id, .. }
            | DurableEvent::TurnInterrupted { turn_id, .. } => Some((Self::Failed, Some(turn_id))),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NeedsAction => "needs_action",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    fn is_end(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveActivityPayload<'a> {
    activity_token: &'a str,
    event: &'static str,
    status: &'static str,
    started_at: i64,
    timestamp: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AndroidRunPayload<'a> {
    platform: &'static str,
    device_token: &'a str,
    run_id: &'a str,
    status: &'static str,
    sequence: i64,
}

async fn deliver_live_activities(
    state: Weak<DaemonState>,
    mut events: Receiver<ThreadEventRecord>,
) {
    loop {
        let record = match events.recv().await {
            Ok(record) => record,
            Err(RecvError::Lagged(missed)) => {
                tracing::warn!(missed, "live activities fell behind the event stream");
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        let Some(state) = state.upgrade() else {
            return;
        };
        let settings = match state.store.get_settings().await {
            Ok(settings) => settings.outbound_notifications,
            Err(_) => {
                tracing::warn!("could not load outbound notification settings");
                continue;
            }
        };
        let Some(mut url) = notification_url(&settings.gateway_url, true) else {
            continue;
        };
        let Ok(client) = state.peer_links.client() else {
            tracing::warn!("outbound notifications HTTP transport is unavailable");
            continue;
        };
        url.set_path(LIVE_ACTIVITY_PATH);
        send_live_activity(&state, client, &url, &record).await;
    }
}

async fn live_activity_started_at(
    store: &CoreStore,
    record: &ThreadEventRecord,
    status: LiveActivityStatus,
    turn_id: Option<&str>,
) -> Result<Option<i64>, CoreError> {
    if let DurableEvent::TurnStarted { started_at_ms, .. } = &record.event {
        return Ok(Some(*started_at_ms));
    }
    if let Some(turn_id) = turn_id
        && status != LiveActivityStatus::Running
    {
        return match store.get_turn(turn_id).await {
            Ok(turn) => Ok(turn
                .filter(|turn| turn.thread_id == record.thread_id)
                .map(|turn| turn.started_at_ms)),
            Err(error) => Err(error),
        };
    }

    // Running updates after a pause require the active turn to have no blockers left.
    // Events without a turn ID use the latest turn if it was active at the event time.
    let thread = match store.get_thread(&record.thread_id).await {
        Ok(thread) => thread,
        Err(error) => return Err(error),
    };
    if (status == LiveActivityStatus::Running && thread.pending_request_kind.is_some())
        || turn_id.is_some_and(|id| thread.latest_turn_id.as_deref() != Some(id))
        || thread
            .latest_turn_finished_at_ms
            .is_some_and(|finished| finished < record.created_at_ms)
    {
        return Ok(None);
    }
    Ok(thread
        .latest_turn_started_at_ms
        .filter(|started| *started <= record.created_at_ms))
}

async fn send_live_activity(
    state: &DaemonState,
    client: &Client,
    url: &Url,
    record: &ThreadEventRecord,
) {
    let Some((status, turn_id)) = LiveActivityStatus::from_event(&record.event) else {
        return;
    };
    let registrations = match state
        .store
        .list_active_live_activities(&record.thread_id, crate::now_ms())
        .await
    {
        Ok(registrations) => registrations,
        Err(_) => {
            tracing::warn!("could not load live activity registrations");
            return;
        }
    };
    if registrations.is_empty() {
        return;
    }
    let started_at_ms = match live_activity_started_at(&state.store, record, status, turn_id).await
    {
        Ok(Some(started_at_ms)) => started_at_ms,
        Ok(None) => return,
        Err(_) => {
            tracing::warn!("could not load the live activity turn start time");
            return;
        }
    };
    let event = if status.is_end() { "end" } else { "update" };
    let status = status.as_str();
    futures_util::stream::iter(registrations)
        .for_each_concurrent(CONCURRENT_TOKENS, |registration| async move {
            if registration.last_status.as_deref() == Some(status) {
                return;
            }
            let push = registration
                .push_id
                .as_deref()
                .zip(registration.push_generation);
            let payload = if let Some(run_id) = registration.activity_token.strip_prefix("fcm:") {
                let (Some(device_token), Some(_)) = (registration.fcm_token.as_deref(), push)
                else {
                    return;
                };
                serde_json::to_vec(&AndroidRunPayload {
                    platform: "fcm",
                    device_token,
                    run_id,
                    status,
                    sequence: record.seq,
                })
            } else {
                serde_json::to_vec(&LiveActivityPayload {
                    activity_token: &registration.activity_token,
                    event,
                    status,
                    started_at: started_at_ms.div_euclid(1_000),
                    timestamp: record.created_at_ms.div_euclid(1_000),
                })
            };
            let body = match payload {
                Ok(body) => body,
                Err(_) => return,
            };
            let result = send_gateway(state, client, url, &body, || async {
                if let Some((id, generation)) = push {
                    match state
                        .store
                        .is_active_push_token_registration(id, generation, crate::now_ms())
                        .await
                    {
                        Ok(true) => {}
                        other => return other,
                    }
                }
                state
                    .store
                    .is_active_live_activity_registration(&registration.id, crate::now_ms())
                    .await
            })
            .await;
            if let (Delivery::TokenUnregistered, Some((id, generation))) = (&result, push)
                && state
                    .store
                    .remove_push_token_if_generation(id, generation)
                    .await
                    .is_err()
            {
                tracing::warn!("could not remove an unregistered push token");
            }
            let store_result = match result {
                Delivery::Accepted if event == "update" => {
                    state
                        .store
                        .record_live_activity_status(&registration.id, status)
                        .await
                }
                Delivery::Accepted | Delivery::TokenUnregistered => state
                    .store
                    .remove_live_activity_registration(&registration.id)
                    .await
                    .map(|_| ()),
                _ => {
                    tracing::debug!("push gateway did not accept a live activity");
                    return;
                }
            };
            if store_result.is_err() {
                tracing::warn!("could not update the live activity registration after delivery");
            }
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ENVIRONMENT: &str = "11111111-1111-4111-8111-111111111111";
    const THREAD: &str = "22222222-2222-4222-8222-222222222222";

    fn record(event: DurableEvent) -> ThreadEventRecord {
        ThreadEventRecord {
            thread_id: THREAD.to_string(),
            seq: 1,
            turn_id: None,
            event,
            created_at_ms: 0,
        }
    }

    #[test]
    fn push_payload_contains_only_delivery_fields_and_generic_alert_metadata() {
        let secret = DurableEvent::UserInputRequested {
            thread_id: THREAD.to_string(),
            turn_id: None,
            request_id: "internal-request-id".to_string(),
            message: "Message with private project title and prompt text".to_string(),
            requested_schema: json!({
                SECRET_SCHEMA_MARKER: {
                    "fields": ["Private credential name"],
                    "reason": "Private reason",
                }
            }),
        };
        let Some(alert) = Alert::from_thread_event(record(secret)) else {
            panic!("secret request should become an alert");
        };
        let collapse_id = alert.collapse_id(ENVIRONMENT);
        let alert = alert.payload(ENVIRONMENT, collapse_id.clone());
        let Ok(encoded) = serde_json::to_value(PushPayload {
            platform: "fcm",
            device_token: "test-push-token",
            alert: &alert,
        }) else {
            panic!("encode alert payload");
        };
        assert_eq!(
            encoded,
            json!({
                "platform": "fcm",
                "deviceToken": "test-push-token",
                "title": "Secret needed",
                "deepLink": format!("kingscode://thread/{ENVIRONMENT}/{THREAD}"),
                "eventKind": "secret_requested",
                "collapseId": collapse_id,
            }),
        );
        assert_eq!(collapse_id.len(), 43);
        assert_eq!(
            thread_link(ENVIRONMENT, Some("private text/secret")),
            INBOX_LINK
        );
        assert_eq!(thread_link(ENVIRONMENT, None), INBOX_LINK);
    }

    #[test]
    fn approval_rules_skip_alerts_and_repeat_events_share_a_collapse_id() {
        let approval = |auto_resolved| {
            record(DurableEvent::PermissionRequested {
                thread_id: THREAD.to_string(),
                turn_id: None,
                approval_id: "approval-id".to_string(),
                tool_name: "private tool".to_string(),
                summary: "private tool details".to_string(),
                payload: json!({"input": "private input"}),
                rule_candidate: None,
                auto_resolved,
            })
        };
        assert!(Alert::from_thread_event(approval(Some(true))).is_none());
        let (Some(first), Some(duplicate)) = (
            Alert::from_thread_event(approval(None)),
            Alert::from_thread_event(approval(None)),
        ) else {
            panic!("interactive approval should become an alert");
        };
        let mut recent = RecentAlerts::default();
        assert!(recent.remember(&first.collapse_id(ENVIRONMENT)));
        assert!(!recent.remember(&duplicate.collapse_id(ENVIRONMENT)));
        let second = Alert {
            event_id: "second-approval-id".to_string(),
            ..first
        };
        assert!(recent.remember(&second.collapse_id(ENVIRONMENT)));
    }

    #[test]
    fn signature_message_matches_gateway_contract_vector() {
        let body = concat!(
            r#"{"platform":"apns","deviceToken":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","#,
            r#""title":"Run finished","deepLink":"kingscode://thread/11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222","#,
            r#""eventKind":"turn_completed","collapseId":"AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM"}"#,
        );
        let Ok(request_id) = Uuid::parse_str("33333333-3333-4333-8333-333333333333") else {
            panic!("invalid fixture request ID");
        };
        assert_eq!(
            request_message(
                GATEWAY_PATH,
                "https://push.example.org",
                1_797_000_000,
                request_id,
                body.as_bytes()
            ),
            "kingscode-push-v1\nPOST\n/v1/push\nhttps://push.example.org\n1797000000\n33333333-3333-4333-8333-333333333333\n-_wUJci83Tp8ABbe57bKOlg5XUfxMdgRKv7Skb4YFj4",
        );
    }

    #[test]
    fn live_activity_statuses_follow_turn_and_interactive_request_events() {
        let started = DurableEvent::TurnStarted {
            thread_id: THREAD.to_string(),
            turn_id: "turn".to_string(),
            turn_index: 1,
            started_at_ms: 1_000,
        };
        let approval = DurableEvent::PermissionRequested {
            thread_id: THREAD.to_string(),
            turn_id: Some("turn".to_string()),
            approval_id: "approval".to_string(),
            tool_name: "private tool".to_string(),
            summary: "private summary".to_string(),
            payload: Value::Null,
            rule_candidate: None,
            auto_resolved: None,
        };
        let automatically_approved = DurableEvent::PermissionRequested {
            thread_id: THREAD.to_string(),
            turn_id: Some("turn".to_string()),
            approval_id: "approval".to_string(),
            tool_name: "private tool".to_string(),
            summary: "private summary".to_string(),
            payload: Value::Null,
            rule_candidate: None,
            auto_resolved: Some(true),
        };
        let approved = DurableEvent::PermissionResolved {
            thread_id: THREAD.to_string(),
            turn_id: Some("turn".to_string()),
            approval_id: "approval".to_string(),
            status: ApprovalStatus::Approved,
            decision: Some(kingscode_protocol::ApprovalDecision::AllowOnce),
        };
        let question = |requested_schema| DurableEvent::UserInputRequested {
            thread_id: THREAD.to_string(),
            turn_id: Some("turn".to_string()),
            request_id: "request".to_string(),
            message: "private question".to_string(),
            requested_schema,
        };
        let answered = DurableEvent::UserInputResolved {
            thread_id: THREAD.to_string(),
            turn_id: Some("turn".to_string()),
            request_id: "request".to_string(),
            status: UserInputStatus::Answered,
            content: Some(json!({ "private": "answer" })),
        };
        let resumed = DurableEvent::ThreadStatusChanged {
            thread_id: THREAD.to_string(),
            status: ThreadStatus::Running,
            message: Some("private status detail".to_string()),
        };
        let completed = DurableEvent::TurnCompleted {
            thread_id: THREAD.to_string(),
            turn_id: "turn".to_string(),
            stop_reason: "end_turn".to_string(),
            finished_at_ms: 2_000,
        };
        let failed = DurableEvent::TurnFailed {
            thread_id: THREAD.to_string(),
            turn_id: "turn".to_string(),
            message: "private error".to_string(),
            auth_required: false,
            failure_class: None,
            usage_limit_reset_at_ms: None,
            finished_at_ms: 2_000,
        };
        let interrupted = DurableEvent::TurnInterrupted {
            thread_id: THREAD.to_string(),
            turn_id: "turn".to_string(),
            reason: "cancelled".to_string(),
            finished_at_ms: 2_000,
        };
        use LiveActivityStatus::{Completed, Failed, NeedsAction, Running};
        for (event, status) in [
            (started, Running),
            (approved, Running),
            (answered, Running),
            (approval, NeedsAction),
            (question(json!({ "type": "object" })), NeedsAction),
            (question(json!({ SECRET_SCHEMA_MARKER: {} })), NeedsAction),
            (completed, Completed),
            (failed, Failed),
            (interrupted, Failed),
        ] {
            assert_eq!(
                LiveActivityStatus::from_event(&event),
                Some((status, Some("turn")))
            );
        }
        assert!(LiveActivityStatus::from_event(&automatically_approved).is_none());
        assert_eq!(
            LiveActivityStatus::from_event(&resumed),
            Some((Running, None))
        );
    }

    #[tokio::test]
    async fn live_activity_delivery_sends_only_contract_fields_and_cleans_up_registrations() {
        use axum::{Json, Router, extract::Request, response::IntoResponse, routing::post};
        use kingscode_core::NewAuthClient;
        use kingscode_protocol::{ProjectAddParams, ThreadCreateParams};
        use ring::signature::{ED25519, UnparsedPublicKey};
        use tokio::{net::TcpListener, sync::mpsc};

        let Ok(data_dir) = tempfile::tempdir() else {
            panic!("create data directory");
        };
        let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
            panic!("bind daemon listener");
        };
        let config = crate::DaemonConfig::new(data_dir.path().to_path_buf(), "test");
        let Ok(daemon) = crate::DaemonHandle::start(listener, config).await else {
            panic!("start daemon");
        };
        let state = daemon.state();
        let Ok(project_dir) = tempfile::tempdir() else {
            panic!("create project directory");
        };
        let Ok(project) = state
            .store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_dir.path().to_string_lossy().into_owned(),
                name: Some("Private project".to_string()),
                setup_script: None,
            })
            .await
        else {
            panic!("create project");
        };
        let Ok(params) = serde_json::from_value::<ThreadCreateParams>(json!({
            "projectId": project.id,
            "title": "Private thread"
        })) else {
            panic!("create thread params");
        };
        let Ok(thread) = state.store.create_thread(params, "opencode").await else {
            panic!("create thread");
        };
        let Ok(turn) = state.store.create_turn(&thread.id).await else {
            panic!("create turn");
        };

        const ACTIVITY_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const EXPIRED_TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        const ANDROID_ID: &str = "fcm:0123456789abcdef0123456789abcdef";
        for (id, token) in [
            ("android-client", ANDROID_ID),
            ("active-client", ACTIVITY_TOKEN),
            ("other-client", EXPIRED_TOKEN),
        ] {
            assert!(
                state
                    .store
                    .insert_auth_client(NewAuthClient {
                        id: id.to_string(),
                        label: "Test phone".to_string(),
                        client_surface: "mobile".to_string(),
                        token_hash: id.to_string(),
                        scopes_json: "[]".to_string(),
                        peer_environment_id: None,
                        mcp_access_json: None,
                        created_at_ms: crate::now_ms(),
                        expires_at_ms: None,
                    })
                    .await
                    .is_ok()
            );
            assert!(matches!(
                state
                    .store
                    .register_live_activity(id, &thread.id, token, crate::now_ms())
                    .await,
                Ok(true)
            ));
        }

        assert!(
            state
                .store
                .register_push_token(kingscode_core::NewPushTokenRegistration {
                    id: "android-push".to_string(),
                    client_id: "android-client".to_string(),
                    platform: "fcm".to_string(),
                    token: "example-fcm-token".to_string(),
                    label: None,
                    now_ms: crate::now_ms(),
                })
                .await
                .is_ok()
        );

        let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
            panic!("bind mock gateway");
        };
        let Ok(address) = listener.local_addr() else {
            panic!("read mock gateway address");
        };
        let origin = format!("http://{address}");
        let Ok(url) = Url::parse(&format!("{origin}{LIVE_ACTIVITY_PATH}")) else {
            panic!("parse mock gateway URL");
        };
        let (received, mut requests) = mpsc::unbounded_channel();
        let gateway = Router::new().route(
            LIVE_ACTIVITY_PATH,
            post(move |request: Request| {
                let received = received.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let Ok(body) = axum::body::to_bytes(body, 4096).await else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };
                    let Ok(Json(payload)) = Json::<Value>::from_bytes(&body) else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };
                    let expired = payload.get("activityToken") == Some(&json!(EXPIRED_TOKEN));
                    let _ = received.send((parts.headers, body, payload));
                    if expired {
                        (
                            StatusCode::GONE,
                            [("X-KingsCode-Error", "token_unregistered")],
                        )
                            .into_response()
                    } else {
                        StatusCode::NO_CONTENT.into_response()
                    }
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, gateway).await });
        let Ok(client) = state.peer_links.client() else {
            panic!("create gateway client");
        };
        let timestamp_ms = turn.started_at_ms + 5_000;
        let mut seq = 0;
        let mut record = |event| {
            seq += 1;
            ThreadEventRecord {
                thread_id: thread.id.clone(),
                seq,
                turn_id: Some(turn.id.clone()),
                event,
                created_at_ms: timestamp_ms,
            }
        };
        let started = record(DurableEvent::TurnStarted {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            turn_index: turn.turn_index,
            started_at_ms: turn.started_at_ms,
        });
        send_live_activity(state, client, &url, &started).await;
        send_live_activity(state, client, &url, &started).await;
        let Ok(registrations) = state
            .store
            .list_active_live_activities(&thread.id, crate::now_ms())
            .await
        else {
            panic!("list registrations after update");
        };
        assert!(matches!(
            registrations.iter().find(|registration| registration.activity_token == ACTIVITY_TOKEN),
            Some(registration) if registrations.len() == 2
                && registration.last_status.as_deref() == Some("running")
        ));

        let requested = record(DurableEvent::UserInputRequested {
            thread_id: thread.id.clone(),
            turn_id: Some(turn.id.clone()),
            request_id: "private request ID".to_string(),
            message: "private question".to_string(),
            requested_schema: json!({ SECRET_SCHEMA_MARKER: { "private": "schema" } }),
        });
        send_live_activity(state, client, &url, &requested).await;
        send_live_activity(state, client, &url, &requested).await;
        let resumed = record(DurableEvent::UserInputResolved {
            thread_id: thread.id.clone(),
            turn_id: Some(turn.id.clone()),
            request_id: "private request ID".to_string(),
            status: UserInputStatus::Answered,
            content: Some(json!({ "private": "answer" })),
        });
        send_live_activity(state, client, &url, &resumed).await;

        let completed = record(DurableEvent::TurnCompleted {
            thread_id: thread.id.clone(),
            turn_id: turn.id.clone(),
            stop_reason: "private details".to_string(),
            finished_at_ms: timestamp_ms,
        });
        send_live_activity(state, client, &url, &completed).await;
        assert!(matches!(
            state.store.list_active_live_activities(&thread.id, crate::now_ms()).await,
            Ok(registrations) if registrations.is_empty()
        ));

        let mut delivered = Vec::new();
        while let Ok((headers, body, payload)) = requests.try_recv() {
            let (Some(public_key), Some(timestamp), Some(request_id), Some(signature)) = (
                headers
                    .get("X-KingsCode-Public-Key")
                    .and_then(|value| value.to_str().ok()),
                headers
                    .get("X-KingsCode-Timestamp")
                    .and_then(|value| value.to_str().ok()),
                headers
                    .get("X-KingsCode-Request-Id")
                    .and_then(|value| value.to_str().ok()),
                headers
                    .get("X-KingsCode-Signature")
                    .and_then(|value| value.to_str().ok()),
            ) else {
                panic!("missing authentication header");
            };
            let (Ok(public_key), Ok(signature)) = (
                URL_SAFE_NO_PAD.decode(public_key),
                URL_SAFE_NO_PAD.decode(signature),
            ) else {
                panic!("malformed authentication header");
            };
            let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(&body));
            let message = format!(
                "kingscode-push-v1\nPOST\n/v1/live-activity\n{origin}\n{timestamp}\n{request_id}\n{digest}"
            );
            assert!(
                UnparsedPublicKey::new(&ED25519, public_key)
                    .verify(message.as_bytes(), &signature)
                    .is_ok()
            );
            delivered.push(payload);
        }
        let payload = |token, event, status| {
            json!({
                "activityToken": token,
                "event": event,
                "status": status,
                "startedAt": turn.started_at_ms.div_euclid(1_000),
                "timestamp": timestamp_ms.div_euclid(1_000),
            })
        };
        let android: Vec<_> = delivered
            .iter()
            .filter(|sent| sent.get("runId").is_some())
            .cloned()
            .collect();
        assert_eq!(
            android,
            [
                (1, "running"),
                (2, "needs_action"),
                (3, "running"),
                (4, "completed")
            ]
            .map(|(sequence, status)| json!({
                "platform": "fcm", "deviceToken": "example-fcm-token",
                "runId": "0123456789abcdef0123456789abcdef", "status": status, "sequence": sequence
            }))
        );
        delivered.retain(|sent| sent.get("runId").is_none());
        let expired = payload(EXPIRED_TOKEN, "update", "running");
        assert_eq!(delivered.iter().filter(|sent| **sent == expired).count(), 1);
        delivered.retain(|sent| *sent != expired);
        assert_eq!(
            delivered,
            [
                payload(ACTIVITY_TOKEN, "update", "running"),
                payload(ACTIVITY_TOKEN, "update", "needs_action"),
                payload(ACTIVITY_TOKEN, "update", "running"),
                payload(ACTIVITY_TOKEN, "end", "completed"),
            ]
        );

        daemon.shutdown().await;
        server.abort();
    }

    #[test]
    fn retries_server_errors_and_requires_the_unregistered_marker() {
        assert_eq!(
            classify_status(StatusCode::NO_CONTENT, false),
            Delivery::Accepted
        );
        assert_eq!(
            classify_status(StatusCode::SERVICE_UNAVAILABLE, false),
            Delivery::Retry
        );
        assert_eq!(
            classify_status(StatusCode::TOO_MANY_REQUESTS, false),
            Delivery::Rejected
        );
        assert_eq!(
            classify_status(StatusCode::GONE, true),
            Delivery::TokenUnregistered
        );
        assert_eq!(classify_status(StatusCode::GONE, false), Delivery::Rejected);
        assert_eq!(
            classify_status(StatusCode::BAD_REQUEST, true),
            Delivery::Rejected
        );
    }

    #[tokio::test(start_paused = true)]
    async fn retries_twice_with_increasing_delays_and_stops_on_permanent_failure() {
        let start = tokio::time::Instant::now();
        let mut attempts = Vec::new();
        assert_eq!(
            with_retries(|| {
                attempts.push(start.elapsed());
                std::future::ready(Delivery::Retry)
            })
            .await,
            Delivery::Retry,
        );
        assert_eq!(
            attempts,
            [
                Duration::ZERO,
                Duration::from_secs(1),
                Duration::from_secs(3)
            ]
        );
        let start = tokio::time::Instant::now();
        assert_eq!(
            with_retries(|| std::future::ready(Delivery::TokenUnregistered)).await,
            Delivery::TokenUnregistered,
        );
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}
