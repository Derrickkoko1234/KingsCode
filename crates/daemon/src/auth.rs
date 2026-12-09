//! Authentication primitives, token/pairing secret generation, scoped caller
//! context, WebSocket tickets, pairing brute-force rate limiting, live client
//! socket tracking, and Axum auth/scope middleware.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use kingscode_core::{AuthClientRecord, AuthPairingTokenRecord};
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

use crate::auth_scope::{AuthScope, parse_scope_list};
use crate::{DaemonError, DaemonState};

/// Cookie carrying browser session credentials created by `POST /api/auth/browser-session`.
pub const SESSION_COOKIE_NAME: &str = "kingscode_session";

/// Unambiguous uppercase alphanumeric alphabet matching `PAIRING_CODE_ALPHABET` in contracts.
pub const PAIRING_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// Length of the random pairing code matching `PAIRING_CODE_LENGTH` in contracts.
pub const PAIRING_CODE_LENGTH: usize = 12;

/// Default time-to-live for one-time pairing codes (10 minutes).
pub const PAIRING_TOKEN_TTL_MS: i64 = 10 * 60 * 1_000;

/// Access token lifetime in seconds (365 days).
pub const ACCESS_TOKEN_TTL_SECS: i64 = 365 * 24 * 60 * 60;

/// Access token lifetime in milliseconds (365 days).
pub const ACCESS_TOKEN_TTL_MS: i64 = ACCESS_TOKEN_TTL_SECS * 1_000;

/// Short-lived single-use WebSocket ticket TTL (30 seconds).
pub const WS_TICKET_TTL_MS: i64 = 30 * 1_000;

/// `media` ticket TTL (10 minutes). Media tickets are reusable until they expire: the preview
/// stream keeps one ticket for reconnects, uploads, and downloads.
pub const MEDIA_TICKET_TTL_MS: i64 = 10 * 60 * 1_000;

const MAX_WS_TICKETS: usize = 4_096;
const PAIRING_RATE_WINDOW_MS: i64 = 60 * 1_000;
const PAIRING_MAX_FAILURES_PER_KEY: usize = 10;
const PAIRING_MAX_GLOBAL_FAILURES: usize = 30;
const PAIRING_BASE_LOCKOUT_MS: i64 = 60 * 1_000;
const PAIRING_MAX_LOCKOUT_MS: i64 = 30 * 60 * 1_000;
const LAST_SEEN_THROTTLE_MS: i64 = 60 * 1_000;
const ACCESS_BROADCAST_CAPACITY: usize = 256;

/// Per-launch secret token protecting local HTTP and WebSocket endpoints.
#[derive(Clone)]
pub struct LaunchToken {
    token: String,
}

impl LaunchToken {
    /// Generates a fresh 256-bit cryptographically random hex token.
    pub fn generate() -> Result<Self, DaemonError> {
        match generate_random_hex_256() {
            Ok(token) => Ok(Self { token }),
            Err(err) => Err(err),
        }
    }

    /// Creates a `LaunchToken` from an explicit string (primarily for tests).
    pub fn from_string(token: String) -> Self {
        Self { token }
    }

    pub fn as_str(&self) -> &str {
        &self.token
    }

    /// Compares `candidate` against this token in constant time.
    pub fn verify_constant_time(&self, candidate: &str) -> bool {
        constant_time_eq(&self.token, candidate)
    }

    /// Verifies an HTTP `Authorization: Bearer <token>` header value in constant time.
    pub fn verify_bearer_header(&self, header_value: &str) -> bool {
        let Some(token_part) = header_value.strip_prefix("Bearer ") else {
            return false;
        };
        self.verify_constant_time(token_part.trim())
    }
}

/// Transport mechanism that authenticated a remote client session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMethod {
    Bearer,
    Cookie,
}

impl SessionMethod {
    /// Returns the T3 wire representation (`"bearer-access-token"` or `"browser-session-cookie"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bearer => "bearer-access-token",
            Self::Cookie => "browser-session-cookie",
        }
    }
}

/// Authenticated caller identity attached to HTTP requests and WebSocket connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// Local desktop/owner process presenting the per-launch token; holds every scope.
    Owner,
    /// Remote paired client persisted in `auth_clients`.
    Client {
        client_id: String,
        session_method: SessionMethod,
    },
}

/// Authenticated caller identity and effective permission scopes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthContext {
    pub principal: Principal,
    pub scopes: Vec<AuthScope>,
    pub expires_at_ms: Option<i64>,
}

impl AuthContext {
    /// Builds the full-privilege owner context for the local `LaunchToken`.
    pub fn owner() -> Self {
        Self {
            principal: Principal::Owner,
            scopes: AuthScope::ALL.to_vec(),
            expires_at_ms: None,
        }
    }

    /// Builds a scoped remote client context.
    pub fn client(
        client_id: String,
        session_method: SessionMethod,
        scopes: Vec<AuthScope>,
        expires_at_ms: Option<i64>,
    ) -> Self {
        Self {
            principal: Principal::Client {
                client_id,
                session_method,
            },
            scopes,
            expires_at_ms,
        }
    }

    /// Reports whether this caller holds `scope`. Owners always have every scope.
    pub fn has(&self, scope: AuthScope) -> bool {
        matches!(self.principal, Principal::Owner) || self.scopes.contains(&scope)
    }

    /// Reports whether this caller is the local daemon owner.
    pub fn is_owner(&self) -> bool {
        matches!(self.principal, Principal::Owner)
    }

    /// Returns the persisted `auth_clients.id` when authenticated as a remote client.
    pub fn client_id(&self) -> Option<&str> {
        match &self.principal {
            Principal::Owner => None,
            Principal::Client { client_id, .. } => Some(client_id.as_str()),
        }
    }

    /// Returns the session method used to authenticate this caller.
    pub fn session_method(&self) -> SessionMethod {
        match &self.principal {
            Principal::Owner => SessionMethod::Bearer,
            Principal::Client { session_method, .. } => *session_method,
        }
    }
}

/// Intended audience of a single-use WebSocket ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsTicketUse {
    Rpc,
    Media,
}

impl WsTicketUse {
    /// Parses `"rpc"` or `"media"` path parameters.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "rpc" => Some(Self::Rpc),
            "media" => Some(Self::Media),
            _ => None,
        }
    }
}

/// In-memory metadata for a single-use WebSocket authentication ticket.
#[derive(Debug, Clone)]
pub struct WsTicket {
    pub principal: Principal,
    pub scopes: Vec<AuthScope>,
    pub session_expires_at_ms: Option<i64>,
    pub ticket_use: Option<WsTicketUse>,
    pub expires_at_ms: i64,
}

/// Broadcast notification emitted whenever pairing links or client sessions change.
#[derive(Debug, Clone)]
pub struct AuthAccessChange {
    pub revision: u64,
    pub kind: AuthAccessChangeKind,
}

/// Concrete delta carried by an [`AuthAccessChange`].
#[derive(Debug, Clone)]
pub enum AuthAccessChangeKind {
    PairingLinkUpserted(AuthPairingTokenRecord),
    PairingLinkRemoved {
        id: String,
    },
    ClientUpserted {
        record: AuthClientRecord,
        connected: bool,
    },
    ClientRemoved {
        session_id: String,
    },
}

/// Outcome of resolving optional authentication headers/cookies on an HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthResolution {
    Authenticated(AuthContext),
    MissingCredential,
    InvalidCredential,
}

#[derive(Debug, Default)]
struct PairingRateEntry {
    window_failures: VecDeque<i64>,
    lockout_count: u32,
    locked_until_ms: Option<i64>,
    pending: usize,
}

#[derive(Debug, Default)]
struct PairingRateLimiter {
    per_key: HashMap<String, PairingRateEntry>,
    global_failures: VecDeque<i64>,
    global_pending: usize,
}

impl PairingRateLimiter {
    fn prune_deque(deque: &mut VecDeque<i64>, cutoff_ms: i64) {
        while let Some(&oldest) = deque.front() {
            if oldest <= cutoff_ms {
                deque.pop_front();
            } else {
                break;
            }
        }
    }

    fn ceil_seconds(remaining_ms: i64) -> u64 {
        let clamped = remaining_ms.max(1_000);
        let secs = (clamped.saturating_add(999)) / 1_000;
        match u64::try_from(secs) {
            Ok(value) => value.max(1),
            Err(_) => 1,
        }
    }

    fn check(&mut self, key: &str, now_ms: i64) -> Result<(), u64> {
        let window_cutoff = now_ms.saturating_sub(PAIRING_RATE_WINDOW_MS);
        Self::prune_deque(&mut self.global_failures, window_cutoff);
        if self.global_failures.len() >= PAIRING_MAX_GLOBAL_FAILURES {
            let retry_ms = match self.global_failures.front() {
                Some(&oldest) => oldest
                    .saturating_add(PAIRING_RATE_WINDOW_MS)
                    .saturating_sub(now_ms),
                None => PAIRING_RATE_WINDOW_MS,
            };
            return Err(Self::ceil_seconds(retry_ms));
        }
        if self.global_failures.len() + self.global_pending >= PAIRING_MAX_GLOBAL_FAILURES {
            return Err(1);
        }

        if let Some(entry) = self.per_key.get_mut(key) {
            if let Some(locked_until) = entry.locked_until_ms {
                if locked_until > now_ms {
                    return Err(Self::ceil_seconds(locked_until.saturating_sub(now_ms)));
                }
                entry.locked_until_ms = None;
            }
            Self::prune_deque(&mut entry.window_failures, window_cutoff);
            if entry.window_failures.len() >= PAIRING_MAX_FAILURES_PER_KEY {
                let retry_ms = match entry.window_failures.front() {
                    Some(&oldest) => oldest
                        .saturating_add(PAIRING_RATE_WINDOW_MS)
                        .saturating_sub(now_ms),
                    None => PAIRING_BASE_LOCKOUT_MS,
                };
                return Err(Self::ceil_seconds(retry_ms));
            }
            if entry.window_failures.len() + entry.pending >= PAIRING_MAX_FAILURES_PER_KEY {
                return Err(1);
            }
        }

        Ok(())
    }

    fn record_failure(&mut self, key: &str, now_ms: i64) {
        let window_cutoff = now_ms.saturating_sub(PAIRING_RATE_WINDOW_MS);
        Self::prune_deque(&mut self.global_failures, window_cutoff);
        self.global_failures.push_back(now_ms);

        let entry = self.per_key.entry(key.to_string()).or_default();
        if let Some(locked_until) = entry.locked_until_ms
            && locked_until <= now_ms
        {
            entry.locked_until_ms = None;
        }
        Self::prune_deque(&mut entry.window_failures, window_cutoff);
        entry.window_failures.push_back(now_ms);

        if entry.window_failures.len() >= PAIRING_MAX_FAILURES_PER_KEY {
            let shift = entry.lockout_count.min(10);
            let multiplier = match 1i64.checked_shl(shift) {
                Some(value) => value,
                None => 1i64 << 10,
            };
            let lockout_ms = PAIRING_BASE_LOCKOUT_MS
                .saturating_mul(multiplier)
                .min(PAIRING_MAX_LOCKOUT_MS);
            entry.lockout_count = entry.lockout_count.saturating_add(1);
            entry.locked_until_ms = Some(now_ms.saturating_add(lockout_ms));
            // Clear the sliding window once lockout begins so the next failure streak after
            // lockout expiry starts a fresh 10-attempt window before escalating backoff again.
            entry.window_failures.clear();
        }
    }

    fn record_success(&mut self, key: &str) {
        if let Some(entry) = self.per_key.get_mut(key) {
            // A success forgives completed failures. Other requests still own their slots.
            *entry = PairingRateEntry {
                pending: entry.pending,
                ..PairingRateEntry::default()
            };
        }
    }

    fn sweep(&mut self, now_ms: i64) {
        let window_cutoff = now_ms.saturating_sub(PAIRING_RATE_WINDOW_MS);
        Self::prune_deque(&mut self.global_failures, window_cutoff);
        self.per_key.retain(|_, entry| {
            Self::prune_deque(&mut entry.window_failures, window_cutoff);
            let still_locked = entry
                .locked_until_ms
                .is_some_and(|locked_until| locked_until > now_ms);
            still_locked || !entry.window_failures.is_empty() || entry.pending > 0
        });
    }
}

enum PairingAttemptOutcome {
    Uncounted,
    Failed(i64),
    Succeeded,
}

/// Holds both rate-limit slots across the database lookup and releases them on every exit.
pub(crate) struct PairingAttempt<'a> {
    limiter: &'a Mutex<PairingRateLimiter>,
    key: String,
    outcome: PairingAttemptOutcome,
}

impl PairingAttempt<'_> {
    /// Converts this reservation to a failure in both windows when it is released.
    pub(crate) fn fail(&mut self, now_ms: i64) {
        self.outcome = PairingAttemptOutcome::Failed(now_ms);
    }

    /// Forgives past failures for this IP when the reservation is released.
    pub(crate) fn succeed(mut self) {
        self.outcome = PairingAttemptOutcome::Succeeded;
    }
}

impl Drop for PairingAttempt<'_> {
    fn drop(&mut self) {
        let mut limiter = self.limiter.lock();
        limiter.global_pending = limiter.global_pending.saturating_sub(1);
        if let Some(entry) = limiter.per_key.get_mut(&self.key) {
            entry.pending = entry.pending.saturating_sub(1);
        }
        match self.outcome {
            PairingAttemptOutcome::Uncounted => {}
            PairingAttemptOutcome::Failed(now_ms) => limiter.record_failure(&self.key, now_ms),
            PairingAttemptOutcome::Succeeded => limiter.record_success(&self.key),
        }
    }
}

/// Open sockets per paired client: `(connection_id, kill signal)` pairs keyed by client id.
type LiveConnections = HashMap<String, Vec<(u64, oneshot::Sender<()>)>>;

/// In-memory runtime state for remote authentication: single-use WS tickets,
/// brute-force pairing rate limiting, live client socket registry, and access
/// change broadcast stream.
pub struct AuthRuntime {
    pub(crate) previews: crate::preview::PreviewRegistry,
    ws_tickets: Mutex<HashMap<String, WsTicket>>,
    pairing_rate_limiter: Mutex<PairingRateLimiter>,
    next_connection_id: AtomicU64,
    live_connections: Mutex<LiveConnections>,
    browser_session_ids: Mutex<HashSet<String>>,
    last_seen_cache: Mutex<HashMap<String, i64>>,
    access_revision: Mutex<u64>,
    access_tx: broadcast::Sender<AuthAccessChange>,
}

impl Default for AuthRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthRuntime {
    /// Creates an empty runtime state for a newly started daemon.
    pub fn new() -> Self {
        let (access_tx, _) = broadcast::channel(ACCESS_BROADCAST_CAPACITY);
        Self {
            previews: crate::preview::PreviewRegistry::default(),
            ws_tickets: Mutex::new(HashMap::new()),
            pairing_rate_limiter: Mutex::new(PairingRateLimiter::default()),
            next_connection_id: AtomicU64::new(0),
            live_connections: Mutex::new(HashMap::new()),
            browser_session_ids: Mutex::new(HashSet::new()),
            last_seen_cache: Mutex::new(HashMap::new()),
            access_revision: Mutex::new(0),
            access_tx,
        }
    }

    /// Mints a single-use WebSocket ticket valid for [`WS_TICKET_TTL_MS`], returning
    /// `(raw_ticket, expires_at_ms)`.
    pub fn issue_ws_ticket(
        &self,
        ctx: &AuthContext,
        ticket_use: Option<WsTicketUse>,
        now_ms: i64,
    ) -> Result<(String, i64), DaemonError> {
        self.issue_ws_ticket_with_ttl(ctx, ticket_use, now_ms, WS_TICKET_TTL_MS)
    }

    /// Mints a single-use WebSocket ticket with an explicit TTL in milliseconds.
    pub fn issue_ws_ticket_with_ttl(
        &self,
        ctx: &AuthContext,
        ticket_use: Option<WsTicketUse>,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<(String, i64), DaemonError> {
        let raw_ticket = match generate_random_hex_256() {
            Ok(secret) => secret,
            Err(err) => return Err(err),
        };
        let hash = sha256_hex(&raw_ticket);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let ticket = WsTicket {
            principal: ctx.principal.clone(),
            scopes: ctx.scopes.clone(),
            session_expires_at_ms: ctx.expires_at_ms,
            ticket_use,
            expires_at_ms,
        };

        let mut map = self.ws_tickets.lock();
        map.retain(|_, item| item.expires_at_ms > now_ms);
        while map.len() >= MAX_WS_TICKETS {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, item)| item.expires_at_ms)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
        map.insert(hash, ticket);
        Ok((raw_ticket, expires_at_ms))
    }

    /// Consumes a single-use WebSocket ticket matching `raw_ticket` and `required_use`.
    ///
    /// Returns `None` if the ticket does not exist, has expired, or is bound to a different
    /// audience (e.g. a `media` ticket presented to the RPC WebSocket).
    pub fn consume_ws_ticket(
        &self,
        raw_ticket: &str,
        required_use: WsTicketUse,
        now_ms: i64,
    ) -> Option<AuthContext> {
        let hash = sha256_hex(raw_ticket);
        let mut map = self.ws_tickets.lock();
        let can_consume = match map.get(&hash) {
            Some(ticket) => {
                if ticket.expires_at_ms <= now_ms {
                    map.remove(&hash);
                    return None;
                }
                ticket.ticket_use.is_none() || ticket.ticket_use == Some(required_use)
            }
            None => false,
        };
        if !can_consume {
            return None;
        }
        let Some(ticket) = map.remove(&hash) else {
            return None;
        };
        Some(AuthContext {
            principal: ticket.principal,
            scopes: ticket.scopes,
            expires_at_ms: ticket.session_expires_at_ms,
        })
    }

    /// Checks a `media` ticket without consuming it, so one ticket covers preview-stream
    /// reconnects, uploads, and downloads until it expires.
    ///
    /// Returns `None` if the ticket does not exist, has expired, or is not bound to `media`.
    pub fn peek_media_ticket(&self, raw_ticket: &str, now_ms: i64) -> Option<AuthContext> {
        let hash = sha256_hex(raw_ticket);
        let mut map = self.ws_tickets.lock();
        let Some(ticket) = map.get(&hash) else {
            return None;
        };
        if ticket.expires_at_ms <= now_ms {
            map.remove(&hash);
            return None;
        }
        if ticket.ticket_use != Some(WsTicketUse::Media) {
            return None;
        }
        Some(AuthContext {
            principal: ticket.principal.clone(),
            scopes: ticket.scopes.clone(),
            expires_at_ms: ticket.session_expires_at_ms,
        })
    }

    /// Reserves per-IP and global capacity, or returns how many seconds to wait before retrying.
    pub(crate) fn reserve_pairing_attempt(
        &self,
        key: String,
        now_ms: i64,
    ) -> Result<PairingAttempt<'_>, u64> {
        let mut limiter = self.pairing_rate_limiter.lock();
        if let Err(retry_after) = limiter.check(&key, now_ms) {
            return Err(retry_after);
        }
        limiter.global_pending += 1;
        limiter.per_key.entry(key.clone()).or_default().pending += 1;
        Ok(PairingAttempt {
            limiter: &self.pairing_rate_limiter,
            key,
            outcome: PairingAttemptOutcome::Uncounted,
        })
    }

    /// Registers a live WebSocket connection for `client_id`.
    ///
    /// Returns `(connection_id, kill_receiver, became_connected)`. Firing the kill signal
    /// instructs the socket task to send `AuthErr { message: "Session revoked" }` and close.
    pub fn register_client_connection(
        &self,
        client_id: &str,
    ) -> (u64, oneshot::Receiver<()>, bool) {
        let connection_id = self
            .next_connection_id
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let (kill_tx, kill_rx) = oneshot::channel();
        let mut connections = self.live_connections.lock();
        let entry = connections.entry(client_id.to_string()).or_default();
        let became_connected = entry.is_empty();
        entry.push((connection_id, kill_tx));
        (connection_id, kill_rx, became_connected)
    }

    /// Removes a closed WebSocket connection for `client_id`.
    /// Returns `true` when that was the last live connection for `client_id`.
    pub fn unregister_client_connection(&self, client_id: &str, connection_id: u64) -> bool {
        let mut connections = self.live_connections.lock();
        let Some(entry) = connections.get_mut(client_id) else {
            return false;
        };
        entry.retain(|(id, _)| *id != connection_id);
        if entry.is_empty() {
            connections.remove(client_id);
            true
        } else {
            false
        }
    }

    /// Reports whether `client_id` currently has at least one live WebSocket connection.
    pub fn is_client_connected(&self, client_id: &str) -> bool {
        self.live_connections
            .lock()
            .get(client_id)
            .is_some_and(|list| !list.is_empty())
    }

    /// Revokes all preview capabilities and signals every registered WebSocket for `client_id`.
    /// Returns the number of registered connections signaled.
    pub fn kick_client(&self, client_id: &str) -> usize {
        self.previews.revoke_client(client_id);
        let removed = self.live_connections.lock().remove(client_id);
        match removed {
            Some(list) => {
                let count = list.len();
                for (_, kill_tx) in list {
                    let _ = kill_tx.send(());
                }
                count
            }
            None => 0,
        }
    }

    /// Immediately signals every live WebSocket for all `client_ids` to terminate.
    pub fn kick_clients(&self, client_ids: &[String]) -> usize {
        let mut total = 0usize;
        for client_id in client_ids {
            total = total.saturating_add(self.kick_client(client_id));
        }
        total
    }

    /// Records that `client_id` was issued as a browser cookie session.
    pub fn mark_browser_session(&self, client_id: &str) {
        self.browser_session_ids
            .lock()
            .insert(client_id.to_string());
    }

    /// Removes `client_id` from the browser-session tracking set (on revoke/logout).
    pub fn unmark_browser_session(&self, client_id: &str) {
        self.browser_session_ids.lock().remove(client_id);
    }

    /// Returns the wire session method for `client_id`.
    pub fn session_method_for_client(&self, client_id: &str) -> SessionMethod {
        if self.browser_session_ids.lock().contains(client_id) {
            SessionMethod::Cookie
        } else {
            SessionMethod::Bearer
        }
    }

    /// Returns `true` at most once per [`LAST_SEEN_THROTTLE_MS`] per client, updating the
    /// cached timestamp when returning `true`.
    pub fn should_touch_last_seen(&self, client_id: &str, now_ms: i64) -> bool {
        let mut cache = self.last_seen_cache.lock();
        if let Some(&previous) = cache.get(client_id)
            && now_ms.saturating_sub(previous) < LAST_SEEN_THROTTLE_MS
        {
            return false;
        }
        cache.insert(client_id.to_string(), now_ms);
        true
    }

    /// Updates the in-memory last-seen throttle timestamp unconditionally (e.g. on WS connect).
    pub fn record_last_seen_now(&self, client_id: &str, now_ms: i64) {
        self.last_seen_cache
            .lock()
            .insert(client_id.to_string(), now_ms);
    }

    /// Returns the latest monotonic access-stream revision number.
    pub fn current_access_revision(&self) -> u64 {
        *self.access_revision.lock()
    }

    /// Subscribes to live access-change notifications for the `auth.access` WS stream.
    pub fn subscribe_access_changes(&self) -> broadcast::Receiver<AuthAccessChange> {
        self.access_tx.subscribe()
    }

    /// Advances the monotonic revision counter and broadcasts `kind` to all `auth.access`
    /// subscribers, returning the new revision.
    pub fn publish_access_change(&self, kind: AuthAccessChangeKind) -> u64 {
        // Subscribers discard older revisions, so allocation and broadcast must share the lock.
        let mut revision = self.access_revision.lock();
        *revision = revision.saturating_add(1);
        let _ = self.access_tx.send(AuthAccessChange {
            revision: *revision,
            kind,
        });
        *revision
    }

    /// Drops expired WebSocket tickets, preview capabilities, and idle rate-limiter buckets.
    pub fn sweep(&self, now_ms: i64) {
        self.previews.sweep();
        {
            let mut tickets = self.ws_tickets.lock();
            tickets.retain(|_, ticket| ticket.expires_at_ms > now_ms);
        }
        self.pairing_rate_limiter.lock().sweep(now_ms);
    }
}

/// Generates 256 bits of cryptographically secure randomness formatted as 64 lowercase hex chars.
pub fn generate_random_hex_256() -> Result<String, DaemonError> {
    let mut bytes = [0u8; 32];
    if let Err(err) = getrandom::fill(&mut bytes) {
        return Err(DaemonError::Internal(format!(
            "failed to generate random secret: {err}"
        )));
    }
    Ok(encode_hex(&bytes))
}

/// Generates a 12-character pairing code from [`PAIRING_CODE_ALPHABET`] using rejection
/// sampling so every character is uniformly distributed without modulo bias.
pub fn generate_pairing_code() -> Result<String, DaemonError> {
    let alphabet_len = PAIRING_CODE_ALPHABET.len();
    let limit = (256usize / alphabet_len) * alphabet_len;
    let mut code = String::with_capacity(PAIRING_CODE_LENGTH);
    let mut buf = [0u8; 32];
    while code.len() < PAIRING_CODE_LENGTH {
        if let Err(err) = getrandom::fill(&mut buf) {
            return Err(DaemonError::Internal(format!(
                "failed to generate random pairing code: {err}"
            )));
        }
        for byte in buf {
            if code.len() >= PAIRING_CODE_LENGTH {
                break;
            }
            let value = usize::from(byte);
            if value >= limit {
                continue;
            }
            if let Some(&ascii) = PAIRING_CODE_ALPHABET.get(value % alphabet_len) {
                code.push(char::from(ascii));
            }
        }
    }
    Ok(code)
}

/// Normalizes user-entered pairing codes by removing whitespace and `-` separators and
/// folding ASCII letters to uppercase.
pub fn normalize_pairing_code(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_whitespace() || ch == '-' {
            continue;
        }
        normalized.push(ch.to_ascii_uppercase());
    }
    normalized
}

/// Computes the lowercase hex SHA-256 digest of `input`.
pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    encode_hex(&digest)
}

/// Compares two strings in constant time with respect to their contents (returning `false`
/// immediately if their byte lengths differ).
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    if left_bytes.len() != right_bytes.len() {
        return false;
    }
    bool::from(left_bytes.ct_eq(right_bytes))
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Formats an epoch-millisecond timestamp as an ISO-8601 UTC string (`Schema.DateTimeUtc`).
pub fn iso_utc_from_ms(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(ts) => ts.to_string(),
        Err(_) => "1970-01-01T00:00:00Z".to_string(),
    }
}

/// Parses a JSON array of scope strings stored in SQLite into sorted [`AuthScope`] values,
/// ignoring unknown entries.
pub fn parse_stored_scopes(scopes_json: &str) -> Vec<AuthScope> {
    let raw_list: Vec<String> = match serde_json::from_str(scopes_json) {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };
    parse_scope_list(raw_list.iter().map(String::as_str))
}

/// Serializes scopes as a JSON array of canonical scope strings for SQLite persistence.
pub fn serialize_stored_scopes(scopes: &[AuthScope]) -> Result<String, DaemonError> {
    let names: Vec<&'static str> = AuthScope::ALL
        .into_iter()
        .filter(|scope| scopes.contains(scope))
        .map(AuthScope::as_str)
        .collect();
    match serde_json::to_string(&names) {
        Ok(json_str) => Ok(json_str),
        Err(err) => Err(DaemonError::Internal(format!(
            "failed to serialize auth scopes: {err}"
        ))),
    }
}

/// Filters `scopes` down to the legacy T3 `scopes` array subset.
pub fn legacy_scopes_for(scopes: &[AuthScope]) -> Vec<AuthScope> {
    scopes
        .iter()
        .copied()
        .filter(|scope| scope.is_legacy())
        .collect()
}

/// Maps a granular scope to its legacy parent scope for `EnvironmentScopeRequiredError.requiredScope`,
/// matching `authScopeRequiredResponse` in `packages/contracts/src/auth.ts`.
pub fn legacy_parent_scope(scope: AuthScope) -> AuthScope {
    match scope {
        AuthScope::FilesystemRead | AuthScope::DiagnosticsRead => AuthScope::OrchestrationRead,
        AuthScope::SettingsWrite
        | AuthScope::ProvidersManage
        | AuthScope::EnvironmentMaintain
        | AuthScope::PreviewOperate
        | AuthScope::SourceControlWrite
        | AuthScope::FilesystemWrite => AuthScope::OrchestrationOperate,
        AuthScope::TerminalRead => AuthScope::TerminalOperate,
        AuthScope::OrchestrationRead
        | AuthScope::OrchestrationOperate
        | AuthScope::TerminalOperate
        | AuthScope::AccessRead
        | AuthScope::AccessWrite => scope,
    }
}

/// Extracts an `Authorization: Bearer <token>` header value.
///
/// Returns `None` when no `Authorization` header is present, `Some(Ok(token))` for a
/// well-formed non-empty Bearer token, and `Some(Err(()))` when an `Authorization` header
/// is present but invalid or uses another scheme.
pub fn extract_bearer_token(headers: &HeaderMap) -> Option<Result<&str, ()>> {
    let Some(raw) = headers.get(header::AUTHORIZATION) else {
        return None;
    };
    let Ok(value) = raw.to_str() else {
        return Some(Err(()));
    };
    let trimmed = value.trim();
    let Some((scheme, rest)) = trimmed.split_once(char::is_whitespace) else {
        return Some(Err(()));
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Some(Err(()));
    }
    let token = rest.trim();
    if token.is_empty() {
        return Some(Err(()));
    }
    Some(Ok(token))
}

/// Extracts the `kingscode_session` cookie value from HTTP `Cookie` headers.
pub fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(header_str) = raw.to_str() else {
            continue;
        };
        for pair in header_str.split(';') {
            let trimmed = pair.trim();
            let Some((name, value)) = trimmed.split_once('=') else {
                continue;
            };
            if name.trim() == SESSION_COOKIE_NAME {
                let candidate = value.trim();
                if !candidate.is_empty() {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

/// Resolves a Bearer token (either the per-launch `LaunchToken` or a persisted `auth_clients`
/// access token) into an [`AuthContext`], best-effort updating `last_seen_at_ms` (throttled).
pub async fn resolve_bearer(state: &DaemonState, raw_token: &str) -> Option<AuthContext> {
    if state.token.verify_constant_time(raw_token) {
        return Some(AuthContext::owner());
    }
    resolve_client_token(state, raw_token, SessionMethod::Bearer).await
}

/// Resolves a persisted client secret presented via `session_method` into an [`AuthContext`].
pub async fn resolve_client_token(
    state: &DaemonState,
    raw_token: &str,
    session_method: SessionMethod,
) -> Option<AuthContext> {
    let now_ms = crate::now_ms();
    let hash = sha256_hex(raw_token);
    let record = match state
        .store
        .find_active_auth_client_by_hash(&hash, now_ms)
        .await
    {
        Ok(Some(record)) => record,
        Ok(None) | Err(_) => return None,
    };

    // Peer credentials only authorize dedicated routes with project and ownership checks.
    if record.client_surface == "peer" || !constant_time_eq(&hash, &record.token_hash) {
        return None;
    }

    if state.auth.should_touch_last_seen(&record.id, now_ms) {
        let store = state.store.clone();
        let client_id = record.id.clone();
        tokio::spawn(async move {
            let _ = store.touch_auth_client_last_seen(&client_id, now_ms).await;
        });
    }

    let scopes = parse_stored_scopes(&record.scopes_json);
    Some(AuthContext::client(
        record.id,
        session_method,
        scopes,
        record.expires_at_ms,
    ))
}

/// Resolves optional HTTP credentials (`Authorization: Bearer` first, then `kingscode_session`
/// cookie) without rejecting missing credentials.
pub async fn resolve_request_auth(state: &DaemonState, headers: &HeaderMap) -> AuthResolution {
    if let Some(bearer_res) = extract_bearer_token(headers) {
        return match bearer_res {
            Ok(token) => match resolve_bearer(state, token).await {
                Some(ctx) => AuthResolution::Authenticated(ctx),
                None => AuthResolution::InvalidCredential,
            },
            Err(()) => AuthResolution::InvalidCredential,
        };
    }

    if let Some(cookie_token) = extract_session_cookie(headers) {
        return match resolve_client_token(state, &cookie_token, SessionMethod::Cookie).await {
            Some(ctx) => AuthResolution::Authenticated(ctx),
            None => AuthResolution::InvalidCredential,
        };
    }

    AuthResolution::MissingCredential
}

/// Builds a 401 `EnvironmentAuthInvalidError` JSON response matching `environmentHttp.ts`.
pub fn auth_invalid_response(reason: &'static str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "_tag": "EnvironmentAuthInvalidError",
            "code": "auth_invalid",
            "reason": reason,
            "traceId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response()
}

/// Builds a 403 `EnvironmentScopeRequiredError` JSON response matching `environmentHttp.ts`.
pub fn scope_required_response(required_permission: AuthScope) -> Response {
    let required_scope = legacy_parent_scope(required_permission);
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": required_scope.as_str(),
            "requiredPermission": required_permission.as_str(),
            "traceId": Uuid::new_v4().to_string(),
        })),
    )
        .into_response()
}

/// Axum middleware that authenticates Bearer or `kingscode_session` cookie credentials into
/// an [`AuthContext`] request extension, returning 401 `EnvironmentAuthInvalidError` otherwise.
pub async fn require_auth(
    State(state): State<Arc<DaemonState>>,
    mut request: Request,
    next: Next,
) -> Response {
    match resolve_request_auth(&state, request.headers()).await {
        AuthResolution::Authenticated(ctx) => {
            request.extensions_mut().insert(ctx);
            next.run(request).await
        }
        AuthResolution::MissingCredential => auth_invalid_response("missing_credential"),
        AuthResolution::InvalidCredential => auth_invalid_response("invalid_credential"),
    }
}

/// Axum middleware requiring the authenticated [`AuthContext`] extension to hold `required_scope`.
pub async fn require_scope_middleware(
    State(required_scope): State<AuthScope>,
    request: Request,
    next: Next,
) -> Response {
    let Some(ctx) = request.extensions().get::<AuthContext>() else {
        return auth_invalid_response("missing_credential");
    };
    if !ctx.has(required_scope) {
        return scope_required_response(required_scope);
    }
    next.run(request).await
}

fn device_type_for_surface(client_surface: &str) -> &'static str {
    match client_surface {
        "desktop" | "cli" => "desktop",
        "mobile-web" | "mobile-app" | "mobile" => "mobile",
        "tablet" => "tablet",
        "bot" => "bot",
        _ => "unknown",
    }
}

/// Formats an active pairing token row as the wire `AuthPairingLink` JSON object.
pub fn format_pairing_link_json(record: &AuthPairingTokenRecord) -> Value {
    let permissions = parse_stored_scopes(&record.scopes_json);
    let scopes = legacy_scopes_for(&permissions);
    let mut object = serde_json::Map::new();
    object.insert("id".to_string(), json!(record.id));
    object.insert("scopes".to_string(), json!(scopes));
    object.insert("permissions".to_string(), json!(permissions));
    object.insert("subject".to_string(), json!("pairing"));
    let trimmed_label = record.label.trim();
    if !trimmed_label.is_empty() {
        object.insert("label".to_string(), json!(trimmed_label));
    }
    object.insert(
        "createdAt".to_string(),
        json!(iso_utc_from_ms(record.created_at_ms)),
    );
    object.insert(
        "expiresAt".to_string(),
        json!(iso_utc_from_ms(record.expires_at_ms)),
    );
    Value::Object(object)
}

/// Formats an active client session row as the wire `AuthClientSession` JSON object.
pub fn format_client_session_json(
    record: &AuthClientRecord,
    connected: bool,
    current: bool,
    method: SessionMethod,
) -> Value {
    let permissions = parse_stored_scopes(&record.scopes_json);
    let scopes = legacy_scopes_for(&permissions);
    let subject = if record.client_surface == "peer" {
        "peer-link"
    } else {
        "client"
    };
    let mut client_meta = serde_json::Map::new();
    let trimmed_label = record.label.trim();
    if !trimmed_label.is_empty() {
        client_meta.insert("label".to_string(), json!(trimmed_label));
    }
    client_meta.insert(
        "deviceType".to_string(),
        json!(device_type_for_surface(&record.client_surface)),
    );
    if matches!(record.client_surface.as_str(), "mobile-web" | "mobile-app") {
        client_meta.insert("surface".to_string(), json!(record.client_surface));
    }

    let expires_at_ms = match record.expires_at_ms {
        Some(ms) => ms,
        None => record.created_at_ms.saturating_add(ACCESS_TOKEN_TTL_MS),
    };
    let last_connected_at = match record.last_seen_at_ms {
        Some(ms) => Value::String(iso_utc_from_ms(ms)),
        None => Value::Null,
    };

    json!({
        "sessionId": record.id,
        "subject": subject,
        "scopes": scopes,
        "permissions": permissions,
        "method": method.as_str(),
        "client": Value::Object(client_meta),
        "issuedAt": iso_utc_from_ms(record.created_at_ms),
        "expiresAt": iso_utc_from_ms(expires_at_ms),
        "lastConnectedAt": last_connected_at,
        "connected": connected,
        "current": current,
    })
}

/// Formats active client session records as wire `AuthClientSession` JSON objects.
pub fn format_client_sessions_json(
    client_sessions: &[AuthClientRecord],
    auth: &AuthRuntime,
    current_client_id: Option<&str>,
) -> Vec<Value> {
    client_sessions
        .iter()
        .map(|record| {
            let connected = auth.is_client_connected(&record.id);
            let current = current_client_id == Some(record.id.as_str());
            let method = auth.session_method_for_client(&record.id);
            format_client_session_json(record, connected, current, method)
        })
        .collect()
}

/// Formats an `AuthAccessStreamEvent` `"snapshot"` payload tailored to `subscriber_client_id`.
pub fn format_access_snapshot_event(
    revision: u64,
    pairing_links: &[AuthPairingTokenRecord],
    client_sessions: &[AuthClientRecord],
    auth: &AuthRuntime,
    subscriber_client_id: Option<&str>,
) -> Value {
    let links_json: Vec<Value> = pairing_links.iter().map(format_pairing_link_json).collect();
    let clients_json = format_client_sessions_json(client_sessions, auth, subscriber_client_id);
    json!({
        "version": 1,
        "revision": revision,
        "type": "snapshot",
        "payload": {
            "pairingLinks": links_json,
            "clientSessions": clients_json,
        },
    })
}

/// Formats an incremental `AuthAccessStreamEvent` tailored to `subscriber_client_id`.
pub fn format_access_change_event(
    change: &AuthAccessChange,
    auth: &AuthRuntime,
    subscriber_client_id: Option<&str>,
) -> Value {
    match &change.kind {
        AuthAccessChangeKind::PairingLinkUpserted(record) => json!({
            "version": 1,
            "revision": change.revision,
            "type": "pairingLinkUpserted",
            "payload": format_pairing_link_json(record),
        }),
        AuthAccessChangeKind::PairingLinkRemoved { id } => json!({
            "version": 1,
            "revision": change.revision,
            "type": "pairingLinkRemoved",
            "payload": { "id": id },
        }),
        AuthAccessChangeKind::ClientUpserted { record, connected } => {
            let current = subscriber_client_id == Some(record.id.as_str());
            let method = auth.session_method_for_client(&record.id);
            json!({
                "version": 1,
                "revision": change.revision,
                "type": "clientUpserted",
                "payload": format_client_session_json(record, *connected, current, method),
            })
        }
        AuthAccessChangeKind::ClientRemoved { session_id } => json!({
            "version": 1,
            "revision": change.revision,
            "type": "clientRemoved",
            "payload": { "sessionId": session_id },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AuthContext, AuthRuntime, MEDIA_TICKET_TTL_MS, PAIRING_CODE_ALPHABET, PAIRING_CODE_LENGTH,
        WsTicketUse, generate_pairing_code, normalize_pairing_code,
    };

    #[test]
    fn concurrent_access_changes_arrive_in_revision_order() {
        let runtime = AuthRuntime::new();
        let mut receiver = runtime.subscribe_access_changes();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    barrier.wait();
                    for _ in 0..8 {
                        runtime.publish_access_change(super::AuthAccessChangeKind::ClientRemoved {
                            session_id: String::from("client"),
                        });
                    }
                });
            }
        });
        for expected in 1..=32 {
            assert_eq!(
                receiver.try_recv().ok().map(|event| event.revision),
                Some(expected)
            );
        }
    }

    #[test]
    fn pairing_code_uses_expected_length_alphabet_and_normalizes_input() {
        let code = match generate_pairing_code() {
            Ok(value) => value,
            Err(err) => panic!("generate pairing code failed: {err}"),
        };
        assert_eq!(code.len(), PAIRING_CODE_LENGTH);
        assert!(
            code.bytes()
                .all(|byte| PAIRING_CODE_ALPHABET.contains(&byte))
        );
        assert_eq!(
            normalize_pairing_code("  q8rz-3nwd 5ktc \n"),
            "Q8RZ3NWD5KTC"
        );
    }

    #[test]
    fn pairing_rate_limiter_locks_out_after_ten_failures_and_caps_globally() {
        let runtime = AuthRuntime::new();
        let now_ms = 1_700_000_000_000i64;
        for offset in 0..10 {
            match runtime.reserve_pairing_attempt("10.0.0.1".to_string(), now_ms + offset) {
                Ok(mut attempt) => attempt.fail(now_ms + offset),
                Err(_) => panic!("pairing slot should be available"),
            }
        }
        // 11th attempt from same IP is locked out for 60s.
        assert!(matches!(
            runtime.reserve_pairing_attempt("10.0.0.1".to_string(), now_ms + 10),
            Err(60)
        ));
        // Another IP is still allowed until global cap (30/min) is reached.
        assert!(
            runtime
                .reserve_pairing_attempt("10.0.0.2".to_string(), now_ms + 10)
                .is_ok()
        );

        let mut reservations = Vec::new();
        for offset in 0..20 {
            let ip = format!("10.0.1.{offset}");
            match runtime.reserve_pairing_attempt(ip, now_ms + 20 + offset) {
                Ok(attempt) => reservations.push(attempt),
                Err(_) => panic!("global pairing slot should be available"),
            }
        }
        // Pending attempts count toward the global cap too. Success frees its slot.
        assert!(matches!(
            runtime.reserve_pairing_attempt("10.0.2.1".to_string(), now_ms + 50),
            Err(1)
        ));
        let Some(successful) = reservations.pop() else {
            panic!("expected a pending reservation");
        };
        successful.succeed();
        assert!(
            runtime
                .reserve_pairing_attempt("10.0.2.1".to_string(), now_ms + 51)
                .is_ok()
        );
    }

    #[test]
    fn ws_ticket_is_single_use_respects_audience_and_expires() {
        let runtime = AuthRuntime::new();
        let owner = AuthContext::owner();
        let now_ms = 1_700_000_000_000i64;

        let (media_ticket, _) =
            match runtime.issue_ws_ticket(&owner, Some(WsTicketUse::Media), now_ms) {
                Ok(pair) => pair,
                Err(err) => panic!("issue media ticket failed: {err}"),
            };
        assert!(
            runtime
                .consume_ws_ticket(&media_ticket, WsTicketUse::Rpc, now_ms + 1)
                .is_none()
        );
        assert!(
            runtime
                .consume_ws_ticket(&media_ticket, WsTicketUse::Media, now_ms + 1)
                .is_some()
        );
        // Second use fails.
        assert!(
            runtime
                .consume_ws_ticket(&media_ticket, WsTicketUse::Media, now_ms + 2)
                .is_none()
        );

        let (expiring_ticket, expires_at) =
            match runtime.issue_ws_ticket_with_ttl(&owner, Some(WsTicketUse::Rpc), now_ms, 500) {
                Ok(pair) => pair,
                Err(err) => panic!("issue expiring ticket failed: {err}"),
            };
        assert!(
            runtime
                .consume_ws_ticket(&expiring_ticket, WsTicketUse::Rpc, expires_at)
                .is_none()
        );
    }

    #[test]
    fn media_ticket_peek_is_reusable_media_only_and_expires() {
        let runtime = AuthRuntime::new();
        let owner = AuthContext::owner();
        let now_ms = 1_700_000_000_000i64;

        let (media_ticket, expires_at) = match runtime.issue_ws_ticket_with_ttl(
            &owner,
            Some(WsTicketUse::Media),
            now_ms,
            MEDIA_TICKET_TTL_MS,
        ) {
            Ok(pair) => pair,
            Err(err) => panic!("issue media ticket failed: {err}"),
        };
        assert!(
            runtime
                .peek_media_ticket(&media_ticket, now_ms + 1)
                .is_some()
        );
        assert!(
            runtime
                .peek_media_ticket(&media_ticket, now_ms + 2)
                .is_some()
        );
        assert!(
            runtime
                .peek_media_ticket(&media_ticket, expires_at)
                .is_none()
        );

        let (rpc_ticket, _) = match runtime.issue_ws_ticket(&owner, Some(WsTicketUse::Rpc), now_ms)
        {
            Ok(pair) => pair,
            Err(err) => panic!("issue rpc ticket failed: {err}"),
        };
        assert!(runtime.peek_media_ticket(&rpc_ticket, now_ms + 1).is_none());
        assert!(runtime.peek_media_ticket("unknown", now_ms + 1).is_none());
    }
}
