//! SQLite persistence, two-tier event bus, and startup crash reconciliation.

pub mod auth_store;
pub mod automation;
pub mod blobs;
pub mod bots;
pub mod bus;
pub mod db;
pub mod environment_meta;
pub mod fork;
pub mod organize;
pub mod peer_link_store;
pub mod queue;
pub mod reconcile;
pub mod retention;
pub mod rules;
pub mod session_import;
pub mod store;
pub mod thread_links;
pub mod thread_messages;
pub mod usage_limit;

use thiserror::Error;

pub use auth_store::{
    AuthClientRecord, AuthPairingTokenRecord, LiveActivityRegistration, NewAuthClient,
    NewAuthPairingToken, NewPushTokenRegistration, PushTokenRegistration,
};
pub use automation::{AutomationRecord, ScheduledTaskClaim, ScheduledTaskRecord};
pub use blobs::{BLOB_SPILL_THRESHOLD_BYTES, BlobRecord, DEFAULT_UNBOUND_BLOB_MAX_AGE_MS};
pub use bots::{BotFailureState, BotItemPatch, BotPatch, NewBot, NewBotItem, NewNotification};
pub use bus::{EventBus, GlobalBroadcastItem, ThreadBroadcastItem};
pub use db::CoreDb;
pub use environment_meta::{EnvironmentMeta, MachineKind};
pub use fork::{ForkThreadRequest, ForkedThread};
pub use peer_link_store::{
    PeerLinkRecord, PeerLinkRequestRecord, PeerLinkRequestStatus, PeerThreadOrigin,
};
pub use reconcile::{ReconcileReport, reconcile_on_startup};
pub use retention::{
    DEFAULT_HISTORY_KEEP_LATEST_PER_PARENT, DEFAULT_HISTORY_RETENTION_MS, HistoryPruneReport,
};
pub use store::{
    ApprovalResolution, CoreStore, ThreadSubscription, TrackedProcess, UserInputResolution,
};
pub use thread_messages::ThreadMessage;

/// Errors returned by `kingscode-core` persistence and event-bus operations.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Database(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
}
