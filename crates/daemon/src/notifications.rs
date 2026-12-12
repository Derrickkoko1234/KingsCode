//! The in-app notification inbox: bots and automations write to it, clients subscribe on topic
//! `notifications`, and the web app shows native OS notifications for new ones.

use std::sync::Arc;

use kingscode_core::NewNotification;
use kingscode_protocol::{
    Notification, NotificationActInput, NotificationActResult, NotificationAction,
    NotificationListResult, NotificationMarkReadInput, NotificationMarkReadResult,
    NotificationSourceKind, RpcError,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::ws::{WsOutbound, map_core_error};

/// The topic a subscribed client receives inbox snapshots on.
pub const TOPIC_NOTIFICATIONS: &str = "notifications";

/// How many of the newest notifications a snapshot carries.
const SNAPSHOT_LIMIT: i64 = 100;

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|err| RpcError {
        code: "invalid_params".to_string(),
        message: format!("Invalid RPC params: {err}"),
    })
}

fn serialize<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError {
        code: "internal_error".to_string(),
        message: format!("Failed to serialize RPC result: {err}"),
    })
}

/// Whether `method` is one of this module's.
pub fn handles(method: &str) -> bool {
    method.starts_with("notifications.")
}

/// Adds one notification to the inbox and tells live subscribers it changed.
pub(crate) async fn notify(
    state: &Arc<DaemonState>,
    mut input: NewNotification,
) -> Result<Notification, String> {
    if input.sound.is_none() {
        input.sound = bot_tone(state, &input).await;
    }
    let notification = match state.store.create_notification(input).await {
        Ok(notification) => notification,
        Err(err) => return Err(err.to_string()),
    };
    let event = if notification.source_kind == NotificationSourceKind::Bot {
        let thread_id = notification.actions.iter().find_map(|action| match action {
            NotificationAction::OpenThread { thread_id } => Some(thread_id.clone()),
            _ => None,
        });
        HubEvent::BotNotificationCreated {
            notification_id: notification.id.clone(),
            thread_id,
        }
    } else {
        HubEvent::NotificationsChanged
    };
    state.automation_hub.publish(event);
    Ok(notification)
}

/// The sound a bot's notification plays, from the bot's own settings; `None` for other sources,
/// for a bot with sound off, and for a bot that can no longer be read.
async fn bot_tone(
    state: &Arc<DaemonState>,
    input: &NewNotification,
) -> Option<kingscode_protocol::BotNotificationTone> {
    if input.source_kind != kingscode_protocol::NotificationSourceKind::Bot {
        return None;
    }
    let Some(bot_id) = input.source_id.as_deref() else {
        return None;
    };
    let home_root = crate::bot_home::bots_root(state.store.data_dir());
    match state.store.get_bot(bot_id, &home_root).await {
        Ok(bot) if bot.notifications.sound => Some(bot.notifications.tone),
        _ => None,
    }
}

/// The newest notifications and how many of them are unread.
async fn inbox_snapshot(state: &Arc<DaemonState>) -> Result<NotificationListResult, RpcError> {
    let notifications = match state.store.list_notifications(SNAPSHOT_LIMIT).await {
        Ok(notifications) => notifications,
        Err(err) => return Err(map_core_error(err)),
    };
    let unread = match state.store.unread_notification_count().await {
        Ok(unread) => unread,
        Err(err) => return Err(map_core_error(err)),
    };
    Ok(NotificationListResult {
        notifications,
        unread,
    })
}

/// The action at `index`; a negative or out-of-range index has none.
fn action_at(actions: &[NotificationAction], index: i64) -> Option<NotificationAction> {
    let index = match usize::try_from(index) {
        Ok(index) => index,
        Err(_) => return None,
    };
    actions.get(index).cloned()
}

/// Dispatches one `notifications.*` RPC. `reply_tx`/`req_seq` are for the streaming methods.
pub(crate) async fn dispatch(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    req_seq: u64,
    subs: &crate::ws::ConnectionSubscriptions,
) -> Result<Value, RpcError> {
    match method {
        "notifications.subscribe" => {
            let snapshot = match inbox_snapshot(state).await {
                Ok(snapshot) => snapshot,
                Err(err) => return Err(err),
            };
            crate::automation_rpc::spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_NOTIFICATIONS,
                |event| {
                    matches!(
                        event,
                        HubEvent::NotificationsChanged | HubEvent::BotNotificationCreated { .. }
                    )
                },
                |state| async move {
                    match inbox_snapshot(&state).await {
                        Ok(snapshot) => serde_json::to_value(snapshot).ok(),
                        Err(_) => None,
                    }
                },
            );
            serialize(snapshot)
        }
        "notifications.markRead" => {
            let input: NotificationMarkReadInput = match parse(params) {
                Ok(input) => input,
                Err(err) => return Err(err),
            };
            let unread = match state.store.mark_notifications_read(&input.ids).await {
                Ok(unread) => unread,
                Err(err) => return Err(map_core_error(err)),
            };
            state.automation_hub.publish(HubEvent::NotificationsChanged);
            serialize(NotificationMarkReadResult { unread })
        }
        "notifications.act" => {
            let input: NotificationActInput = match parse(params) {
                Ok(input) => input,
                Err(err) => return Err(err),
            };
            let notification = match state.store.get_notification(&input.id).await {
                Ok(notification) => notification,
                Err(err) => return Err(map_core_error(err)),
            };
            let ids = vec![input.id.clone()];
            if let Err(err) = state.store.mark_notifications_read(&ids).await {
                return Err(map_core_error(err));
            }
            state.automation_hub.publish(HubEvent::NotificationsChanged);
            let action = action_at(&notification.actions, input.action_index);
            serialize(NotificationActResult { action })
        }
        other => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("no notifications handler for {other}"),
        }),
    }
}
