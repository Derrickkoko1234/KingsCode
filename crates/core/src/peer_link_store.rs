//! Persistence for outbound credentials, inbound thread ownership, and peer-link request cards.

use kingscode_protocol::{DurableEvent, RuntimeMode, UserInputStatus};
use serde_json::{Value, json};

use crate::CoreError;
use crate::store::{CoreStore, db_err, parse_runtime_mode};

/// Outbound link, including the recoverable credential kept in the private daemon database.
#[derive(Clone, PartialEq, Eq)]
pub struct PeerLinkRecord {
    pub environment_id: String,
    pub label: String,
    pub urls_json: String,
    pub access_json: String,
    pub bearer_token: String,
    pub issuer_session_id: String,
    pub linked_at_ms: i64,
    pub expires_at_ms: i64,
    pub last_reached_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub peer_public_key: Option<String>,
}

type PeerLinkRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    Option<String>,
    Option<String>,
);

impl From<PeerLinkRow> for PeerLinkRecord {
    fn from(
        (
            environment_id,
            label,
            urls_json,
            access_json,
            bearer_token,
            issuer_session_id,
            linked_at_ms,
            expires_at_ms,
            last_reached_at_ms,
            last_error,
            peer_public_key,
        ): PeerLinkRow,
    ) -> Self {
        Self {
            environment_id,
            label,
            urls_json,
            access_json,
            bearer_token,
            issuer_session_id,
            linked_at_ms,
            expires_at_ms,
            last_reached_at_ms,
            last_error,
            peer_public_key,
        }
    }
}

/// The inbound credential and execution limits assigned at thread creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerThreadOrigin {
    pub client_id: String,
    pub runtime_ceiling: RuntimeMode,
    pub worktree_only: bool,
}

/// States of a durable peer-link request card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerLinkRequestStatus {
    Pending,
    Answering,
    Linked,
    Declined,
    Failed,
}

impl PeerLinkRequestStatus {
    fn parse(raw: &str) -> Result<Self, CoreError> {
        match raw {
            "pending" => Ok(Self::Pending),
            "answering" => Ok(Self::Answering),
            "linked" => Ok(Self::Linked),
            "declined" => Ok(Self::Declined),
            "failed" => Ok(Self::Failed),
            _ => Err(CoreError::InvalidState(
                "invalid peer link request status".to_string(),
            )),
        }
    }
}

/// A peer-link request and its current state, separate from interactive agent prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerLinkRequestRecord {
    pub request_id: String,
    pub thread_id: String,
    pub turn_id: Option<String>,
    pub status: PeerLinkRequestStatus,
}

impl CoreStore {
    /// Lists saved outbound links, newest first with deterministic ordering for ties.
    pub async fn list_peer_links(&self) -> Result<Vec<PeerLinkRecord>, CoreError> {
        sqlx::query_as::<_, PeerLinkRow>(
            "SELECT environment_id, label, urls_json, access_json, bearer_token, issuer_session_id,
                    linked_at_ms, expires_at_ms, last_reached_at_ms, last_error, peer_public_key
             FROM peer_links ORDER BY linked_at_ms DESC, environment_id ASC",
        )
        .fetch_all(self.db().reader())
        .await
        .map(|rows| rows.into_iter().map(PeerLinkRecord::from).collect())
        .map_err(|error| db_err("list peer links", error))
    }

    /// Fetches the saved credential generation for an environment, if present.
    pub async fn get_peer_link(
        &self,
        environment_id: &str,
    ) -> Result<Option<PeerLinkRecord>, CoreError> {
        sqlx::query_as::<_, PeerLinkRow>(
            "SELECT environment_id, label, urls_json, access_json, bearer_token, issuer_session_id,
                    linked_at_ms, expires_at_ms, last_reached_at_ms, last_error, peer_public_key
             FROM peer_links WHERE environment_id = ?",
        )
        .bind(environment_id)
        .fetch_optional(self.db().reader())
        .await
        .map(|row| row.map(PeerLinkRecord::from))
        .map_err(|error| db_err("get peer link", error))
    }

    /// Installs a credential atomically, replacing the previous link for this environment.
    pub async fn upsert_peer_link(&self, link: &PeerLinkRecord) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO peer_links (environment_id, label, urls_json, access_json, bearer_token,
                 issuer_session_id, linked_at_ms, expires_at_ms, last_reached_at_ms, last_error,
                 peer_public_key)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(environment_id) DO UPDATE SET label = excluded.label,
                 urls_json = excluded.urls_json, access_json = excluded.access_json,
                 bearer_token = excluded.bearer_token, issuer_session_id = excluded.issuer_session_id,
                 linked_at_ms = excluded.linked_at_ms, expires_at_ms = excluded.expires_at_ms,
                 last_reached_at_ms = excluded.last_reached_at_ms, last_error = excluded.last_error,
                 peer_public_key = excluded.peer_public_key",
        )
        .bind(&link.environment_id)
        .bind(&link.label)
        .bind(&link.urls_json)
        .bind(&link.access_json)
        .bind(&link.bearer_token)
        .bind(&link.issuer_session_id)
        .bind(link.linked_at_ms)
        .bind(link.expires_at_ms)
        .bind(link.last_reached_at_ms)
        .bind(&link.last_error)
        .bind(&link.peer_public_key)
        .execute(self.db().writer())
        .await
        .map(|_| ())
        .map_err(|error| db_err("upsert peer link", error))
    }

    /// Records a probe for the matching credential. Failure preserves the last successful time.
    pub async fn record_peer_link_reachability(
        &self,
        environment_id: &str,
        issuer_session_id: &str,
        reached_at_ms: Option<i64>,
        error: Option<&str>,
    ) -> Result<bool, CoreError> {
        sqlx::query(
            "UPDATE peer_links SET
                 last_reached_at_ms = COALESCE(MAX(last_reached_at_ms, ?1), ?1, last_reached_at_ms),
                 last_error = CASE WHEN ?1 IS NULL THEN ?2 ELSE NULL END
             WHERE environment_id = ?3 AND issuer_session_id = ?4",
        )
        .bind(reached_at_ms)
        .bind(error)
        .bind(environment_id)
        .bind(issuer_session_id)
        .execute(self.db().writer())
        .await
        .map(|result| result.rows_affected() != 0)
        .map_err(|error| db_err("record peer reachability", error))
    }

    /// Removes only the specified credential generation, returning false if it has changed.
    pub async fn remove_peer_link(
        &self,
        environment_id: &str,
        issuer_session_id: &str,
    ) -> Result<bool, CoreError> {
        sqlx::query("DELETE FROM peer_links WHERE environment_id = ? AND issuer_session_id = ?")
            .bind(environment_id)
            .bind(issuer_session_id)
            .execute(self.db().writer())
            .await
            .map(|result| result.rows_affected() != 0)
            .map_err(|error| db_err("remove peer link", error))
    }

    /// Fetches a thread's peer ownership and ceiling. Incomplete ownership fails closed.
    pub async fn get_peer_thread_origin(
        &self,
        thread_id: &str,
    ) -> Result<Option<PeerThreadOrigin>, CoreError> {
        let row = match sqlx::query_as::<_, (Option<String>, Option<String>, bool)>(
            "SELECT peer_client_id, peer_runtime_ceiling, peer_worktree_only FROM threads WHERE id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(row) => row,
            Err(error) => return Err(db_err("get peer thread origin", error)),
        };
        match row {
            Some((Some(client_id), Some(ceiling), worktree_only)) => parse_runtime_mode(&ceiling)
                .map(|runtime_ceiling| {
                    Some(PeerThreadOrigin {
                        client_id,
                        runtime_ceiling,
                        worktree_only,
                    })
                }),
            Some((None, None, false)) | None => Ok(None),
            _ => Err(CoreError::InvalidState(
                "incomplete peer thread origin".to_string(),
            )),
        }
    }

    /// Persists an approval card and its initial event together. Only display fields enter the log.
    pub async fn insert_peer_link_request(
        &self,
        request_id: &str,
        thread_id: &str,
        turn_id: Option<&str>,
        reason: &str,
        requested_schema: Value,
    ) -> Result<(), CoreError> {
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(error) => return Err(db_err("begin peer link request", error)),
        };
        if let Err(error) = sqlx::query(
            "INSERT INTO peer_link_requests (request_id, thread_id, turn_id, status)
             VALUES (?, ?, ?, 'pending')",
        )
        .bind(request_id)
        .bind(thread_id)
        .bind(turn_id)
        .execute(&mut *tx)
        .await
        {
            return Err(db_err("insert peer link request", error));
        }
        let mut schema = json!({"kind": "kingscode.peer-link", "reason": reason});
        if let Some(fields) = schema.as_object_mut() {
            for key in ["url", "environmentId", "label", "hint", "requestedAccess"] {
                if let Some(value) = requested_schema.get(key).and_then(Value::as_str) {
                    fields.insert(key.to_string(), json!(value));
                }
            }
        }
        let event = DurableEvent::UserInputRequested {
            request_id: request_id.to_string(),
            thread_id: thread_id.to_string(),
            turn_id: turn_id.map(str::to_string),
            message: reason.to_string(),
            requested_schema: schema,
        };
        self.append_peer_request_event(
            tx,
            thread_id.to_string(),
            turn_id.map(str::to_string),
            event,
        )
        .await
    }

    /// Fetches one approval card by its stored request ID.
    pub async fn get_peer_link_request(
        &self,
        request_id: &str,
    ) -> Result<Option<PeerLinkRequestRecord>, CoreError> {
        let row = sqlx::query_as::<_, (String, String, Option<String>, String)>(
            "SELECT request_id, thread_id, turn_id, status FROM peer_link_requests WHERE request_id = ?",
        )
        .bind(request_id)
        .fetch_optional(self.db().reader())
        .await;
        match row {
            Ok(Some((request_id, thread_id, turn_id, status))) => {
                PeerLinkRequestStatus::parse(&status).map(|status| {
                    Some(PeerLinkRequestRecord {
                        request_id,
                        thread_id,
                        turn_id,
                        status,
                    })
                })
            }
            Ok(None) => Ok(None),
            Err(error) => Err(db_err("get peer link request", error)),
        }
    }

    /// Claims a card before any exchange. Only the first caller for the correct thread wins.
    pub async fn claim_peer_link_request(
        &self,
        request_id: &str,
        thread_id: &str,
    ) -> Result<bool, CoreError> {
        sqlx::query(
            "UPDATE peer_link_requests SET status = 'answering'
             WHERE request_id = ? AND thread_id = ? AND status = 'pending'",
        )
        .bind(request_id)
        .bind(thread_id)
        .execute(self.db().writer())
        .await
        .map(|result| result.rows_affected() != 0)
        .map_err(|error| db_err("claim peer link request", error))
    }

    /// Commits a claimed request's terminal state alongside its resolution event.
    pub async fn finish_peer_link_request(
        &self,
        request_id: &str,
        status: PeerLinkRequestStatus,
        outcome: Option<Value>,
    ) -> Result<bool, CoreError> {
        let (link_status, input_status) = match status {
            PeerLinkRequestStatus::Linked => ("linked", UserInputStatus::Answered),
            PeerLinkRequestStatus::Declined => ("declined", UserInputStatus::Declined),
            PeerLinkRequestStatus::Failed => ("failed", UserInputStatus::Answered),
            _ => {
                return Err(CoreError::InvalidInput(
                    "terminal peer link request status required".to_string(),
                ));
            }
        };
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(error) => return Err(db_err("begin peer link resolution", error)),
        };
        let (thread_id, turn_id) = match sqlx::query_as::<_, (String, Option<String>)>(
            "UPDATE peer_link_requests SET status = ?
             WHERE request_id = ? AND status = 'answering' RETURNING thread_id, turn_id",
        )
        .bind(link_status)
        .bind(request_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Ok(false),
            Err(error) => return Err(db_err("finish peer link request", error)),
        };
        let mut content = json!({"linkStatus": link_status});
        if let (Some(outcome), Some(fields)) = (outcome, content.as_object_mut()) {
            for key in [
                "linkedEnvironmentId",
                "linkedLabel",
                "linkedAccess",
                "failure",
            ] {
                if let Some(value) = outcome.get(key).and_then(Value::as_str) {
                    fields.insert(key.to_string(), json!(value));
                }
            }
        }
        let event = DurableEvent::UserInputResolved {
            request_id: request_id.to_string(),
            thread_id: thread_id.clone(),
            turn_id: turn_id.clone(),
            status: input_status,
            content: Some(content),
        };
        self.append_peer_request_event(tx, thread_id, turn_id, event)
            .await
            .map(|()| true)
    }

    /// Marks requests interrupted during exchange as failed without retrying a one-use code.
    pub async fn recover_interrupted_peer_link_requests(&self) -> Result<(), CoreError> {
        let requests = match sqlx::query_scalar::<_, String>(
            "SELECT request_id FROM peer_link_requests WHERE status = 'answering'",
        )
        .fetch_all(self.db().reader())
        .await
        {
            Ok(requests) => requests,
            Err(error) => return Err(db_err("list interrupted peer link requests", error)),
        };
        for request_id in requests {
            if let Err(error) = self.finish_peer_link_request(
                &request_id,
                PeerLinkRequestStatus::Failed,
                Some(json!({"failure": "The daemon restarted while linking. Check your existing links before trying again."})),
            ).await {
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use kingscode_protocol::{ThreadCreateParams, WorkspaceMode};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;
    use crate::{CoreDb, NewAuthClient, NewAuthPairingToken, ThreadBroadcastItem};

    fn checked<T, E: Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }

    #[tokio::test]
    async fn upgrades_0029_and_preserves_existing_threads_clients_and_codes() {
        let temp = checked(tempfile::tempdir());
        let pool = checked(
            SqlitePoolOptions::new()
                .connect_with(
                    SqliteConnectOptions::new()
                        .filename(temp.path().join(crate::db::DB_FILENAME))
                        .create_if_missing(true),
                )
                .await,
        );
        checked(sqlx::migrate!("./migrations").run_to(29, &pool).await);
        for statement in [
            "INSERT INTO projects (id, name, root_path, default_branch, created_at_ms, updated_at_ms)
             VALUES ('old-project', 'Old project', '/old-repo', 'main', 1, 1)",
            "INSERT INTO threads (id, project_id, title, provider, provider_agent_id, workspace_mode,
                 status, created_at_ms, updated_at_ms)
             VALUES ('old-thread', 'old-project', 'Old thread', 'acp', 'codex', 'local', 'idle', 1, 1)",
            "INSERT INTO auth_clients (id, label, client_surface, token_hash, scopes_json, created_at_ms)
             VALUES ('old-client', 'Old client', 'web', 'old-client-hash', '[]', 1)",
            "INSERT INTO auth_pairing_tokens (id, token_hash, label, scopes_json, expires_at_ms, created_at_ms)
             VALUES ('old-code', 'old-code-hash', 'Old pairing code', '[]', 1000, 1)",
        ] {
            checked(sqlx::query(statement).execute(&pool).await);
        }
        pool.close().await;
        let store = CoreStore::new(checked(CoreDb::open(temp.path()).await));
        assert_eq!(
            checked(store.get_thread("old-thread").await).title,
            "Old thread"
        );
        assert!(checked(store.get_peer_thread_origin("old-thread").await).is_none());
        assert!(
            checked(
                store
                    .set_thread_runtime_mode("old-thread", RuntimeMode::FullAccess)
                    .await
            )
            .runtime_mode
                == RuntimeMode::FullAccess
        );
        assert!(
            checked(store.find_active_auth_client_by_id("old-client", 2).await)
                .is_some_and(|client| client.label == "Old client")
        );
        assert!(
            checked(
                store
                    .find_active_auth_pairing_token_by_hash("old-code-hash", 2)
                    .await
            )
            .is_some_and(|token| token.peer_access_json.is_none())
        );
        assert!(checked(store.list_peer_links().await).is_empty());

        let params: ThreadCreateParams = checked(serde_json::from_value(json!({
            "projectId": "old-project", "provider": "acp", "workspaceMode": "worktree",
            "runtimeMode": "auto-accept-edits", "worktreePath": "/peer-worktree",
        })));
        let origin = PeerThreadOrigin {
            client_id: "peer-client".to_string(),
            runtime_ceiling: RuntimeMode::AutoAcceptEdits,
            worktree_only: true,
        };
        let thread = checked(
            store
                .create_peer_thread(params.clone(), "codex", origin.clone())
                .await,
        );
        assert_eq!(thread.workspace_mode, WorkspaceMode::Worktree);
        assert!(
            store
                .update_thread_workspace(&thread.id, None, Some(None))
                .await
                .is_err()
        );
        checked(
            store
                .update_thread_workspace(
                    &thread.id,
                    None,
                    Some(Some("/other-peer-worktree".into())),
                )
                .await,
        );
        assert_eq!(
            checked(store.get_thread(&thread.id).await)
                .worktree_path
                .as_deref(),
            Some("/other-peer-worktree")
        );
        assert_eq!(
            checked(store.get_peer_thread_origin(&thread.id).await),
            Some(origin.clone())
        );
        assert!(
            store
                .set_thread_runtime_mode(&thread.id, RuntimeMode::Auto)
                .await
                .is_err()
        );
        assert_eq!(
            checked(store.get_thread(&thread.id).await).runtime_mode,
            origin.runtime_ceiling
        );
        checked(
            store
                .set_thread_runtime_mode(&thread.id, RuntimeMode::ApprovalRequired)
                .await,
        );
        let mut elevated = params;
        elevated.runtime_mode = Some(RuntimeMode::FullAccess);
        assert!(
            store
                .create_peer_thread(elevated, "codex", origin)
                .await
                .is_err()
        );

        let mut live = checked(store.subscribe_thread(&thread.id, 0).await).live_rx;
        assert!(
            store
                .insert_peer_link_request(
                    "failed-insert",
                    &thread.id,
                    Some("missing-turn"),
                    "link",
                    json!({}),
                )
                .await
                .is_err()
        );
        assert!(checked(store.get_peer_link_request("failed-insert").await).is_none());
        assert!(live.try_recv().is_err());
        checked(
            store
                .insert_peer_link_request(
                    "card",
                    &thread.id,
                    None,
                    "Inspect the other project",
                    json!({"hint": "remote", "pairingCode": "excluded"}),
                )
                .await,
        );
        let ThreadBroadcastItem::Durable(requested) = checked(live.try_recv()) else {
            panic!("expected committed request event");
        };
        assert_eq!(requested.seq, 1);
        let DurableEvent::UserInputRequested {
            requested_schema, ..
        } = requested.event
        else {
            panic!("expected the request card");
        };
        assert_eq!(
            requested_schema,
            json!({
                "kind": "kingscode.peer-link", "reason": "Inspect the other project", "hint": "remote",
            })
        );
        assert!(!checked(
            store.claim_peer_link_request("card", "wrong-thread").await
        ));
        assert!(checked(
            store.claim_peer_link_request("card", &thread.id).await
        ));
        assert!(!checked(
            store.claim_peer_link_request("card", &thread.id).await
        ));
        checked(store.recover_interrupted_peer_link_requests().await);
        assert!(
            checked(store.get_peer_link_request("card").await)
                .is_some_and(|record| record.status == PeerLinkRequestStatus::Failed)
        );
        let ThreadBroadcastItem::Durable(resolved) = checked(live.try_recv()) else {
            panic!("expected committed resolution event");
        };
        assert_eq!(resolved.seq, 2);
        assert!(!checked(
            store
                .finish_peer_link_request("card", PeerLinkRequestStatus::Declined, None)
                .await
        ));
    }

    #[tokio::test]
    async fn outgoing_probes_and_removals_are_generation_guarded() {
        let temp = checked(tempfile::tempdir());
        let store = CoreStore::new(checked(CoreDb::open(temp.path()).await));
        let mut link = PeerLinkRecord {
            environment_id: "peer".to_string(),
            label: "Linked environment".to_string(),
            urls_json: "[]".to_string(),
            access_json: "{}".to_string(),
            bearer_token: "test-value".to_string(),
            issuer_session_id: "first".to_string(),
            linked_at_ms: 1,
            expires_at_ms: 100,
            last_reached_at_ms: None,
            last_error: None,
            peer_public_key: None,
        };
        checked(store.upsert_peer_link(&link).await);
        assert!(checked(store.get_peer_link("peer").await).is_some_and(|saved| saved == link));
        link.issuer_session_id = "second".to_string();
        link.peer_public_key = Some("test-public-key".to_string());
        checked(store.upsert_peer_link(&link).await);
        assert!(checked(store.list_peer_links().await) == vec![link]);
        assert!(!checked(
            store
                .record_peer_link_reachability("peer", "first", Some(3), None)
                .await
        ));
        assert!(!checked(store.remove_peer_link("peer", "first").await));
        assert!(checked(
            store
                .record_peer_link_reachability("peer", "second", Some(4), None)
                .await
        ));
        assert!(checked(
            store
                .record_peer_link_reachability("peer", "second", None, Some("unreachable"))
                .await
        ));
        assert!(
            checked(store.get_peer_link("peer").await)
                .is_some_and(|link| link.last_reached_at_ms == Some(4)
                    && link.last_error.as_deref() == Some("unreachable")
                    && link.peer_public_key.as_deref() == Some("test-public-key"))
        );
        assert!(checked(
            store
                .record_peer_link_reachability("peer", "second", Some(5), None)
                .await
        ));
        assert!(checked(store.get_peer_link("peer").await)
            .is_some_and(|link| link.last_reached_at_ms == Some(5) && link.last_error.is_none()));
        assert!(checked(store.remove_peer_link("peer", "second").await));
        assert!(checked(store.list_peer_links().await).is_empty());
    }

    #[tokio::test]
    async fn redemption_rolls_back_consumption_after_a_client_insert_failure() {
        for is_peer in [false, true] {
            let temp = checked(tempfile::tempdir());
            let store = CoreStore::new(checked(CoreDb::open(temp.path()).await));
            let grant =
                json!({"projectIds": null, "workspace": "worktree-only", "access": "read-only"})
                    .to_string();
            let mut client = NewAuthClient {
                id: "duplicate".to_string(),
                label: "Peer".to_string(),
                token_hash: "first-client-hash".to_string(),
                client_surface: if is_peer { "peer" } else { "web" }.to_string(),
                peer_environment_id: is_peer.then(|| "their-environment".to_string()),
                mcp_access_json: is_peer.then(|| grant.clone()),
                scopes_json: r#"["orchestration:read"]"#.to_string(),
                created_at_ms: 1,
                expires_at_ms: Some(100),
            };
            checked(store.insert_auth_client(client.clone()).await);
            checked(
                store
                    .insert_auth_pairing_token(NewAuthPairingToken {
                        id: "peer-code".to_string(),
                        token_hash: "code-hash".to_string(),
                        label: "Peer".to_string(),
                        client_kind: if is_peer { "peer_link" } else { "client" }.to_string(),
                        peer_access_json: is_peer.then_some(grant),
                        scopes_json: client.scopes_json.clone(),
                        max_uses: 1,
                        created_at_ms: 1,
                        expires_at_ms: 100,
                    })
                    .await,
            );
            assert!(
                store
                    .redeem_pairing_token("code-hash", 2, client.clone())
                    .await
                    .is_err()
            );
            assert!(
                checked(
                    store
                        .find_active_auth_pairing_token_by_hash("code-hash", 2)
                        .await
                )
                .is_some_and(|record| record.use_count == 0)
            );
            client.id = "new-client".to_string();
            client.token_hash = "new-client-hash".to_string();
            assert!(checked(store.redeem_pairing_token("code-hash", 3, client).await).is_some());
            assert!(
                checked(
                    store
                        .find_active_auth_pairing_token_by_hash("code-hash", 3)
                        .await
                )
                .is_none()
            );
        }
    }
}
