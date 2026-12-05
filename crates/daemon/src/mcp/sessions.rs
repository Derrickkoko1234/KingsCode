//! Per-agent-session bearer tokens for the MCP server.
//!
//! Each token is 256 random bits, separate from the UI's launch token, and maps server-side to
//! the one thread (and its project and agent) the session belongs to. Tokens are compared in
//! constant time and stop working the moment the session is revoked.

use std::sync::Arc;

use base64::Engine;
use parking_lot::Mutex;
use subtle::ConstantTimeEq;
use tokio::sync::watch;

/// What a token stands for. Tools only ever act for this thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSessionInfo {
    pub thread_id: String,
    pub project_id: String,
    pub agent_id: String,
}

struct Entry {
    token: String,
    info: Arc<McpSessionInfo>,
    /// Flips to `true` on revoke so calls waiting on the user stop at once.
    ended: watch::Sender<bool>,
}

/// A looked-up session: who it is and a signal for when it ends.
pub struct ActiveSession {
    pub info: Arc<McpSessionInfo>,
    pub ended: watch::Receiver<bool>,
}

/// The live sessions, keyed by token.
#[derive(Default)]
pub struct McpSessions {
    entries: Mutex<Vec<Entry>>,
}

/// Index of the entry holding `candidate`. Every entry is compared (no early exit) so timing
/// does not reveal how much of a guess matched.
fn find_in_constant_time(entries: &[Entry], candidate: &[u8]) -> Option<usize> {
    let mut found = None;
    for (index, entry) in entries.iter().enumerate() {
        if bool::from(entry.token.as_bytes().ct_eq(candidate)) {
            found = Some(index);
        }
    }
    found
}

impl McpSessions {
    /// Registers a session and returns its new bearer token.
    ///
    /// # Errors
    /// The system random source failed.
    pub fn issue(&self, info: McpSessionInfo) -> Result<String, String> {
        let mut bytes = [0u8; 32];
        if let Err(err) = getrandom::fill(&mut bytes) {
            return Err(format!("failed to generate MCP session token: {err}"));
        }
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let (ended, _receiver) = watch::channel(false);
        self.entries.lock().push(Entry {
            token: token.clone(),
            info: Arc::new(info),
            ended,
        });
        Ok(token)
    }

    /// Ends the session for `token` and returns whose it was; `None` (a no-op) for an unknown
    /// token.
    pub fn revoke(&self, token: &str) -> Option<Arc<McpSessionInfo>> {
        let mut entries = self.entries.lock();
        let Some(index) = find_in_constant_time(&entries, token.as_bytes()) else {
            return None;
        };
        let entry = entries.swap_remove(index);
        // Nobody may be listening; that is fine.
        let _ = entry.ended.send(true);
        Some(entry.info)
    }

    /// The live session for a `Authorization: Bearer` header value.
    pub fn lookup_bearer(&self, header_value: &str) -> Option<ActiveSession> {
        let Some(token) = header_value.strip_prefix("Bearer ") else {
            return None;
        };
        let entries = self.entries.lock();
        let Some(index) = find_in_constant_time(&entries, token.trim().as_bytes()) else {
            return None;
        };
        let Some(entry) = entries.get(index) else {
            return None;
        };
        Some(ActiveSession {
            info: Arc::clone(&entry.info),
            ended: entry.ended.subscribe(),
        })
    }

    /// Number of live sessions.
    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.lock().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(thread: &str) -> McpSessionInfo {
        McpSessionInfo {
            thread_id: thread.to_string(),
            project_id: "project".to_string(),
            agent_id: "claude".to_string(),
        }
    }

    #[test]
    fn issued_tokens_are_256_bit_unique_and_resolve_to_their_thread() {
        let sessions = McpSessions::default();
        let Ok(first) = sessions.issue(info("t1")) else {
            panic!("issue failed");
        };
        let Ok(second) = sessions.issue(info("t2")) else {
            panic!("issue failed");
        };
        assert_ne!(first, second);
        // 32 bytes as unpadded base64url.
        assert_eq!(first.len(), 43);
        let Some(active) = sessions.lookup_bearer(&format!("Bearer {second}")) else {
            panic!("expected a session");
        };
        assert_eq!(active.info.thread_id, "t2");
    }

    #[test]
    fn wrong_malformed_and_revoked_tokens_are_rejected() {
        let sessions = McpSessions::default();
        let Ok(token) = sessions.issue(info("t1")) else {
            panic!("issue failed");
        };
        assert!(sessions.lookup_bearer("Bearer nope").is_none());
        assert!(sessions.lookup_bearer(&token).is_none(), "scheme required");
        assert!(sessions.lookup_bearer("Basic abc").is_none());
        let Some(active) = sessions.lookup_bearer(&format!("Bearer {token}")) else {
            panic!("expected a session");
        };
        // Revoking reports whose session ended, and only once.
        assert_eq!(
            sessions.revoke(&token).map(|info| info.thread_id.clone()),
            Some("t1".to_string())
        );
        assert!(
            sessions.revoke(&token).is_none(),
            "revoking twice is a no-op"
        );
        assert!(sessions.lookup_bearer(&format!("Bearer {token}")).is_none());
        assert!(*active.ended.borrow(), "waiters are told the session ended");
        assert!(sessions.is_empty());
    }
}
