//! Inbound peer grants and request lifetimes, isolated from browser and owner authentication.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, header};
use kingscode_core::CoreError;
use kingscode_protocol::Thread;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::DaemonState;
use crate::auth::{constant_time_eq, extract_bearer_token, parse_stored_scopes, sha256_hex};
use crate::auth_scope::AuthScope;

/// Supported peer orchestration access levels, using the inherited T3 literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PeerAccess {
    ReadOnly,
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

impl PeerAccess {
    /// Parses exactly one of the five peer access literals.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read-only" => Some(Self::ReadOnly),
            "approval-required" => Some(Self::ApprovalRequired),
            "auto-accept-edits" => Some(Self::AutoAcceptEdits),
            "auto" => Some(Self::Auto),
            "full-access" => Some(Self::FullAccess),
            _ => None,
        }
    }

    /// Returns the canonical T3 access literal.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ApprovalRequired => "approval-required",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
        }
    }

    /// Returns the scopes implied by this level, used only on dedicated peer surfaces.
    pub fn scopes(self) -> Vec<AuthScope> {
        match self {
            Self::ReadOnly => vec![AuthScope::OrchestrationRead],
            Self::FullAccess => vec![
                AuthScope::OrchestrationRead,
                AuthScope::OrchestrationOperate,
                AuthScope::SettingsWrite,
                AuthScope::SourceControlWrite,
            ],
            Self::ApprovalRequired | Self::AutoAcceptEdits | Self::Auto => vec![
                AuthScope::OrchestrationRead,
                AuthScope::OrchestrationOperate,
            ],
        }
    }
}

/// Where a peer may execute turns. Read operations are independent of this policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PeerWorkspace {
    #[default]
    WorktreeOnly,
    LocalAndWorktree,
}

/// Effective peer grant issued and enforced by the receiving environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerGrant {
    pub access: PeerAccess,
    pub project_ids: Option<Vec<String>>,
    pub workspace: PeerWorkspace,
    pub allow_client_pairing: bool,
}

impl PeerGrant {
    /// Decodes and validates the persisted grant.
    pub fn from_stored(raw: &str) -> Option<Self> {
        serde_json::from_str(raw).ok()
    }
}

impl<'de> Deserialize<'de> for PeerGrant {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct GrantFields {
            access: PeerAccess,
            // The field is mandatory because null explicitly authorizes every registered project.
            project_ids: serde_json::Value,
            workspace: PeerWorkspace,
            #[serde(default)]
            allow_client_pairing: bool,
        }

        let fields = match GrantFields::deserialize(deserializer) {
            Ok(fields) => fields,
            Err(error) => return Err(error),
        };
        let project_ids = match serde_json::from_value::<Option<Vec<String>>>(fields.project_ids) {
            Ok(ids) => ids,
            Err(error) => return Err(serde::de::Error::custom(error)),
        };
        if let Some(ids) = &project_ids {
            let mut seen = HashSet::new();
            if ids.is_empty()
                || ids
                    .iter()
                    .any(|id| id.is_empty() || id.trim() != id || !seen.insert(id))
            {
                return Err(serde::de::Error::custom("invalid peer project allowlist"));
            }
        }
        Ok(Self {
            access: fields.access,
            project_ids,
            workspace: fields.workspace,
            allow_client_pairing: fields.allow_client_pairing,
        })
    }
}

/// Authenticated inbound peer. This identity is deliberately separate from generic auth contexts.
#[derive(Debug, Clone)]
pub struct PeerPrincipal {
    pub client_id: String,
    pub environment_id: String,
    pub grant: PeerGrant,
    pub scopes: Vec<AuthScope>,
    pub expires_at_ms: i64,
}

impl PeerPrincipal {
    /// Checks the effective, server-derived scope on this peer session.
    pub fn has(&self, scope: AuthScope) -> bool {
        self.scopes.contains(&scope)
    }
}

/// Failures from peer authentication and scoped authorization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerAuthError {
    Unauthorized,
    Forbidden,
    ThreadNotFound,
    Internal,
}

/// Authenticates only an active peer bearer, with no cookies, launch tokens, or browser Origins.
pub async fn authenticate_peer(
    state: &DaemonState,
    headers: &HeaderMap,
) -> Result<PeerPrincipal, PeerAuthError> {
    let has_origin = headers.contains_key(header::ORIGIN);
    if has_origin {
        return Err(PeerAuthError::Forbidden);
    }
    let hash = match extract_bearer_token(headers) {
        Some(Ok(token)) => sha256_hex(token),
        _ => return Err(PeerAuthError::Unauthorized),
    };
    let now_ms = crate::now_ms();
    let record = match state
        .store
        .find_active_auth_client_by_hash(&hash, now_ms)
        .await
    {
        Ok(Some(record))
            if record.client_surface == "peer" && constant_time_eq(&hash, &record.token_hash) =>
        {
            record
        }
        Ok(_) => return Err(PeerAuthError::Unauthorized),
        Err(_) => return Err(PeerAuthError::Internal),
    };
    let Some(environment_id) = record
        .peer_environment_id
        .filter(|id| !id.trim().is_empty())
    else {
        return Err(PeerAuthError::Unauthorized);
    };
    let Some(expires_at_ms) = record.expires_at_ms else {
        return Err(PeerAuthError::Unauthorized);
    };
    let Some(grant) = record
        .mcp_access_json
        .as_deref()
        .and_then(PeerGrant::from_stored)
    else {
        return Err(PeerAuthError::Unauthorized);
    };
    let stored_scopes = parse_stored_scopes(&record.scopes_json);
    let mut scopes = grant.access.scopes();
    scopes.retain(|scope| stored_scopes.contains(scope));
    if state.auth.should_touch_last_seen(&record.id, now_ms) {
        let store = state.store.clone();
        let client_id = record.id.clone();
        tokio::spawn(async move {
            let _ = store.touch_auth_client_last_seen(&client_id, now_ms).await;
        });
    }
    Ok(PeerPrincipal {
        client_id: record.id,
        environment_id,
        grant,
        scopes,
        expires_at_ms,
    })
}

/// Registration guard for a peer request or SSE stream.
pub struct PeerConnection {
    state: Arc<DaemonState>,
    client_id: String,
    connection_id: u64,
    kill: oneshot::Receiver<()>,
    expiry: std::pin::Pin<Box<tokio::time::Sleep>>,
}

impl PeerConnection {
    /// Waits until the client is revoked or expires. Callers prioritize this over work or delivery.
    pub async fn cancelled(&mut self) {
        tokio::select! {
            biased;
            _ = &mut self.kill => {}
            _ = &mut self.expiry => {}
        }
    }
}

impl Drop for PeerConnection {
    fn drop(&mut self) {
        self.state
            .auth
            .unregister_client_connection(&self.client_id, self.connection_id);
    }
}

/// Registers before rechecking the active row so a concurrent revoke cannot miss the request.
pub async fn register_peer_connection(
    state: &Arc<DaemonState>,
    principal: &PeerPrincipal,
) -> Result<PeerConnection, PeerAuthError> {
    let (connection_id, kill, _) = state.auth.register_client_connection(&principal.client_id);
    let now_ms = crate::now_ms();
    let expiry_ms = principal.expires_at_ms.saturating_sub(now_ms);
    let mut connection = PeerConnection {
        state: state.clone(),
        client_id: principal.client_id.clone(),
        connection_id,
        kill,
        expiry: Box::pin(tokio::time::sleep(Duration::from_millis(
            expiry_ms.max(0).unsigned_abs(),
        ))),
    };
    if expiry_ms <= 0 {
        return Err(PeerAuthError::Unauthorized);
    }
    match state
        .store
        .find_active_peer_client_by_id(&principal.client_id, now_ms)
        .await
    {
        Ok(Some(record))
            if record.peer_environment_id.as_deref() == Some(principal.environment_id.as_str())
                && record.expires_at_ms == Some(principal.expires_at_ms)
                && principal.expires_at_ms > crate::now_ms()
                && matches!(
                    connection.kill.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ) =>
        {
            Ok(connection)
        }
        Ok(_) => Err(PeerAuthError::Unauthorized),
        Err(_) => Err(PeerAuthError::Internal),
    }
}

/// Checks the project allowlist. A denied project is treated as absent on scoped reads.
pub fn require_peer_project(
    principal: &PeerPrincipal,
    project_id: &str,
) -> Result<(), PeerAuthError> {
    match &principal.grant.project_ids {
        Some(ids) if !ids.iter().any(|id| id == project_id) => Err(PeerAuthError::ThreadNotFound),
        _ => Ok(()),
    }
}

/// Resolves the target and checks its stored project against the peer grant.
pub async fn require_peer_thread(
    state: &DaemonState,
    principal: &PeerPrincipal,
    thread_id: &str,
) -> Result<Thread, PeerAuthError> {
    if !principal.has(AuthScope::OrchestrationRead) {
        return Err(PeerAuthError::Forbidden);
    }
    match state.store.get_thread(thread_id).await {
        Ok(thread) => require_peer_project(principal, &thread.project_id).map(|()| thread),
        Err(CoreError::NotFound(_)) => Err(PeerAuthError::ThreadNotFound),
        Err(_) => Err(PeerAuthError::Internal),
    }
}

/// Detects replacement of a thread while an authorized read assembled its response.
pub async fn recheck_peer_thread(
    state: &DaemonState,
    principal: &PeerPrincipal,
    original: &Thread,
) -> Result<(), PeerAuthError> {
    let current = match require_peer_thread(state, principal, &original.id).await {
        Ok(current) => current,
        Err(error) => return Err(error),
    };
    if current.project_id != original.project_id || current.created_at_ms != original.created_at_ms
    {
        return Err(PeerAuthError::ThreadNotFound);
    }
    Ok(())
}
