//! Projects live daemon events into content-free push and webhook alerts.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use kingscode_protocol::{
    ApprovalStatus, DurableEvent, OutboundNotificationSettings, SECRET_SCHEMA_MARKER,
    ThreadEventRecord, UserInputStatus,
};
use reqwest::{Client, Response, StatusCode, Url, header::CONTENT_TYPE};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::ws::notification_url;

const GATEWAY_PATH: &str = "/v1/push";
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
    let mut inbox_events = state.automation_hub.subscribe();
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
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

fn request_message(origin: &str, timestamp: i64, request_id: Uuid, body: &[u8]) -> String {
    let body_hash = URL_SAFE_NO_PAD.encode(Sha256::digest(body));
    format!(
        "kingscode-push-v1\nPOST\n{GATEWAY_PATH}\n{origin}\n{timestamp}\n{request_id}\n{body_hash}"
    )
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
    let origin = url.origin().ascii_serialization();
    let public_key = state.peer_identity.public_key();
    futures_util::stream::iter(registrations)
        .for_each_concurrent(CONCURRENT_TOKENS, |registration| {
            let origin = &origin;
            let public_key = &public_key;
            async move {
                let body = match serde_json::to_vec(&PushPayload {
                    platform: &registration.platform,
                    device_token: &registration.token,
                    alert,
                }) {
                    Ok(body) => body,
                    Err(_) => return,
                };
                // A timeout can mean the gateway already delivered this push. Retries carry
                // the same request ID and body so the gateway can return the previous result.
                let request_id = Uuid::new_v4();
                let result = with_retries(|| async {
                    match state
                        .store
                        .is_active_push_token_registration(
                            &registration.id,
                            registration.generation,
                            crate::now_ms(),
                        )
                        .await
                    {
                        Ok(true) => {}
                        Ok(false) => return Delivery::Rejected,
                        Err(_) => {
                            tracing::warn!("could not check push token registration");
                            return Delivery::Rejected;
                        }
                    }
                    let timestamp = crate::now_ms().div_euclid(1_000);
                    let message = request_message(origin, timestamp, request_id, &body);
                    let signature = state.peer_identity.sign_push_request(message.as_bytes());
                    classify_response(
                        client
                            .post(url.clone())
                            .header(CONTENT_TYPE, "application/json")
                            .header("X-KingsCode-Public-Key", public_key)
                            .header("X-KingsCode-Timestamp", timestamp.to_string())
                            .header("X-KingsCode-Request-Id", request_id.to_string())
                            .header("X-KingsCode-Signature", signature)
                            .body(body.clone())
                            .timeout(HTTP_TIMEOUT)
                            .send()
                            .await,
                        true,
                    )
                })
                .await;
                match result {
                    Delivery::Accepted => {}
                    Delivery::TokenUnregistered => {
                        if state
                            .store
                            .remove_push_token_if_generation(
                                &registration.id,
                                registration.generation,
                            )
                            .await
                            .is_err()
                        {
                            tracing::warn!("could not remove an unregistered push token");
                        }
                    }
                    _ => tracing::debug!("push gateway did not accept an alert"),
                }
            }
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
                "https://push.example.org",
                1_797_000_000,
                request_id,
                body.as_bytes()
            ),
            "kingscode-push-v1\nPOST\n/v1/push\nhttps://push.example.org\n1797000000\n33333333-3333-4333-8333-333333333333\n-_wUJci83Tp8ABbe57bKOlg5XUfxMdgRKv7Skb4YFj4",
        );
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
