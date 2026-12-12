//! SQLite persistence for remote-control pairing tokens (`auth_pairing_tokens`)
//! and paired client sessions (`auth_clients`).
//!
//! Pairing codes and bearer tokens are stored only as SHA-256 hex hashes.

use sqlx::{SqliteConnection, sqlite::SqliteRow};
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, row_i64, row_opt_i64, row_opt_str, row_str};

const PAIRING_TOKEN_COLUMNS: &str = "id, token_hash, label, scopes_json, client_kind, max_uses, \
                                     use_count, expires_at_ms, revoked_at_ms, created_at_ms, peer_access_json";

const AUTH_CLIENT_COLUMNS: &str = "id, label, client_surface, token_hash, scopes_json, \
                                   peer_environment_id, mcp_access_json, created_at_ms, \
                                   last_seen_at_ms, expires_at_ms, revoked_at_ms";
const PUSH_TOKEN_COLUMNS: &str = "id, client_id, platform, token, label, generation, \
                                  created_at_ms, updated_at_ms";

/// A push token registered by an active paired client.
pub struct PushTokenRegistration {
    pub id: String,
    pub client_id: String,
    pub platform: String,
    pub token: String,
    pub label: Option<String>,
    pub generation: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Parameters for registering or replacing a client's token for one platform.
pub struct NewPushTokenRegistration {
    pub id: String,
    pub client_id: String,
    pub platform: String,
    pub token: String,
    pub label: Option<String>,
    pub now_ms: i64,
}

/// A paired client's Live Activity registration for a thread.
#[derive(sqlx::FromRow)]
pub struct LiveActivityRegistration {
    /// Identifies this token generation and changes whenever the token changes.
    pub id: String,
    pub activity_token: String,
    /// Resolved from the same paired client only for Android notifications.
    pub fcm_token: Option<String>,
    pub push_id: Option<String>,
    pub push_generation: Option<i64>,
    /// The most recent status accepted for this generation.
    pub last_status: Option<String>,
}

fn row_to_push_token(row: &SqliteRow) -> Result<PushTokenRegistration, CoreError> {
    let id = match row_str(row, "id") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let client_id = match row_str(row, "client_id") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let platform = match row_str(row, "platform") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let token = match row_str(row, "token") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let label = match row_opt_str(row, "label") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let generation = match row_i64(row, "generation") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let updated_at_ms = match row_i64(row, "updated_at_ms") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    Ok(PushTokenRegistration {
        id,
        client_id,
        platform,
        token,
        label,
        generation,
        created_at_ms,
        updated_at_ms,
    })
}

/// Persisted one-time (or bounded-use) pairing token row from `auth_pairing_tokens`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPairingTokenRecord {
    pub id: String,
    pub token_hash: String,
    pub label: String,
    pub scopes_json: String,
    pub client_kind: String,
    pub peer_access_json: Option<String>,
    pub max_uses: i64,
    pub use_count: i64,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

/// Parameters for inserting a new pairing token into `auth_pairing_tokens`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAuthPairingToken {
    pub id: String,
    pub token_hash: String,
    pub label: String,
    pub scopes_json: String,
    pub client_kind: String,
    pub peer_access_json: Option<String>,
    pub max_uses: i64,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
}

/// Persisted paired client session row from `auth_clients`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthClientRecord {
    pub id: String,
    pub label: String,
    pub client_surface: String,
    pub token_hash: String,
    pub scopes_json: String,
    pub peer_environment_id: Option<String>,
    pub mcp_access_json: Option<String>,
    pub created_at_ms: i64,
    pub last_seen_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
}

/// Parameters for inserting a newly paired client session into `auth_clients`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAuthClient {
    pub id: String,
    pub label: String,
    pub client_surface: String,
    pub token_hash: String,
    pub scopes_json: String,
    pub peer_environment_id: Option<String>,
    pub mcp_access_json: Option<String>,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

fn row_to_pairing_token(row: &SqliteRow) -> Result<AuthPairingTokenRecord, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let token_hash = match row_str(row, "token_hash") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let label = match row_str(row, "label") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let scopes_json = match row_str(row, "scopes_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let client_kind = match row_str(row, "client_kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let max_uses = match row_i64(row, "max_uses") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let use_count = match row_i64(row, "use_count") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let expires_at_ms = match row_i64(row, "expires_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let revoked_at_ms = match row_opt_i64(row, "revoked_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let peer_access_json = match row_opt_str(row, "peer_access_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(AuthPairingTokenRecord {
        peer_access_json,
        id,
        token_hash,
        label,
        scopes_json,
        client_kind,
        max_uses,
        use_count,
        expires_at_ms,
        revoked_at_ms,
        created_at_ms,
    })
}

fn row_to_auth_client(row: &SqliteRow) -> Result<AuthClientRecord, CoreError> {
    let id = match row_str(row, "id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let label = match row_str(row, "label") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let client_surface = match row_str(row, "client_surface") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let token_hash = match row_str(row, "token_hash") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let scopes_json = match row_str(row, "scopes_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let peer_environment_id = match row_opt_str(row, "peer_environment_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let mcp_access_json = match row_opt_str(row, "mcp_access_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let created_at_ms = match row_i64(row, "created_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let last_seen_at_ms = match row_opt_i64(row, "last_seen_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let expires_at_ms = match row_opt_i64(row, "expires_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let revoked_at_ms = match row_opt_i64(row, "revoked_at_ms") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    Ok(AuthClientRecord {
        id,
        label,
        client_surface,
        token_hash,
        scopes_json,
        peer_environment_id,
        mcp_access_json,
        created_at_ms,
        last_seen_at_ms,
        expires_at_ms,
        revoked_at_ms,
    })
}

async fn insert_auth_client(
    connection: &mut SqliteConnection,
    input: NewAuthClient,
) -> Result<AuthClientRecord, CoreError> {
    if let Err(err) = sqlx::query(
        "INSERT INTO auth_clients \
             (id, label, client_surface, token_hash, scopes_json, peer_environment_id, \
              mcp_access_json, created_at_ms, last_seen_at_ms, expires_at_ms, revoked_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, NULL)",
    )
    .bind(&input.id)
    .bind(&input.label)
    .bind(&input.client_surface)
    .bind(&input.token_hash)
    .bind(&input.scopes_json)
    .bind(&input.peer_environment_id)
    .bind(&input.mcp_access_json)
    .bind(input.created_at_ms)
    .bind(input.expires_at_ms)
    .execute(connection)
    .await
    {
        return Err(db_err("insert auth_clients", err));
    }

    Ok(AuthClientRecord {
        id: input.id,
        label: input.label,
        client_surface: input.client_surface,
        token_hash: input.token_hash,
        scopes_json: input.scopes_json,
        peer_environment_id: input.peer_environment_id,
        mcp_access_json: input.mcp_access_json,
        created_at_ms: input.created_at_ms,
        last_seen_at_ms: None,
        expires_at_ms: input.expires_at_ms,
        revoked_at_ms: None,
    })
}

impl CoreStore {
    /// Inserts a new pairing token into `auth_pairing_tokens` with `use_count = 0`.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails (for example on a duplicate `id` or `token_hash`).
    pub async fn insert_auth_pairing_token(
        &self,
        input: NewAuthPairingToken,
    ) -> Result<AuthPairingTokenRecord, CoreError> {
        if let Err(err) = sqlx::query(
            "INSERT INTO auth_pairing_tokens \
             (id, token_hash, label, scopes_json, client_kind, max_uses, use_count, \
              expires_at_ms, revoked_at_ms, created_at_ms, peer_access_json) \
             VALUES (?, ?, ?, ?, ?, ?, 0, ?, NULL, ?, ?)",
        )
        .bind(&input.id)
        .bind(&input.token_hash)
        .bind(&input.label)
        .bind(&input.scopes_json)
        .bind(&input.client_kind)
        .bind(input.max_uses)
        .bind(input.expires_at_ms)
        .bind(input.created_at_ms)
        .bind(&input.peer_access_json)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("insert auth_pairing_tokens", err));
        }

        Ok(AuthPairingTokenRecord {
            id: input.id,
            token_hash: input.token_hash,
            label: input.label,
            scopes_json: input.scopes_json,
            client_kind: input.client_kind,
            peer_access_json: input.peer_access_json,
            max_uses: input.max_uses,
            use_count: 0,
            expires_at_ms: input.expires_at_ms,
            revoked_at_ms: None,
            created_at_ms: input.created_at_ms,
        })
    }

    /// Looks up an active (unrevoked, unexpired, unused-up) pairing token by its SHA-256 hex hash.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to execute or decode the query.
    pub async fn find_active_auth_pairing_token_by_hash(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<Option<AuthPairingTokenRecord>, CoreError> {
        let query = format!(
            "SELECT {PAIRING_TOKEN_COLUMNS} FROM auth_pairing_tokens \
             WHERE token_hash = ? \
               AND use_count < max_uses \
               AND revoked_at_ms IS NULL \
               AND expires_at_ms > ?"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(token_hash)
            .bind(now_ms)
            .fetch_optional(self.db().reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("find active auth_pairing_tokens", err)),
        };
        match row {
            Some(row) => match row_to_pairing_token(&row) {
                Ok(record) => Ok(Some(record)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Atomically increments `use_count` on an active pairing token matching `token_hash` and
    /// returns the updated row, or `Ok(None)` if the token does not exist, is revoked, is expired,
    /// or has already reached `max_uses`.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to update or decode the row.
    pub async fn consume_auth_pairing_token_by_hash(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<Option<AuthPairingTokenRecord>, CoreError> {
        // Single atomic UPDATE guarded by `use_count < max_uses` prevents concurrent replays of
        // the same pairing code from issuing multiple client sessions.
        let query = format!(
            "UPDATE auth_pairing_tokens \
             SET use_count = use_count + 1 \
             WHERE token_hash = ? AND client_kind <> 'peer_link' \
               AND use_count < max_uses \
               AND revoked_at_ms IS NULL \
               AND expires_at_ms > ? \
             RETURNING {PAIRING_TOKEN_COLUMNS}"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(token_hash)
            .bind(now_ms)
            .fetch_optional(self.db().writer())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("consume auth_pairing_tokens", err)),
        };
        match row {
            Some(row) => match row_to_pairing_token(&row) {
                Ok(record) => Ok(Some(record)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Lists all active (unrevoked, unexpired, not yet exhausted) pairing tokens, newest first.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read or decode rows.
    pub async fn list_active_auth_pairing_tokens(
        &self,
        now_ms: i64,
    ) -> Result<Vec<AuthPairingTokenRecord>, CoreError> {
        let query = format!(
            "SELECT {PAIRING_TOKEN_COLUMNS} FROM auth_pairing_tokens \
             WHERE use_count < max_uses \
               AND revoked_at_ms IS NULL \
               AND expires_at_ms > ? \
             ORDER BY created_at_ms DESC"
        );
        let rows = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(now_ms)
            .fetch_all(self.db().reader())
            .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list active auth_pairing_tokens", err)),
        };
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_pairing_token(row) {
                Ok(record) => records.push(record),
                Err(err) => return Err(err),
            }
        }
        Ok(records)
    }

    /// Marks the pairing token with `id` revoked if it has not already been revoked.
    /// Returns `true` if a row was updated.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to update the row.
    pub async fn revoke_auth_pairing_token(
        &self,
        id: &str,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query(
            "UPDATE auth_pairing_tokens \
             SET revoked_at_ms = ? \
             WHERE id = ? AND revoked_at_ms IS NULL",
        )
        .bind(now_ms)
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() > 0),
            Err(err) => Err(db_err("revoke auth_pairing_tokens", err)),
        }
    }

    /// Inserts a newly paired client session into `auth_clients`.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails (for example on a duplicate `id` or `token_hash`).
    pub async fn insert_auth_client(
        &self,
        input: NewAuthClient,
    ) -> Result<AuthClientRecord, CoreError> {
        let mut connection = match self.db().writer().acquire().await {
            Ok(connection) => connection,
            Err(err) => return Err(db_err("acquire auth writer", err)),
        };
        insert_auth_client(&mut connection, input).await
    }

    /// Consumes an active pairing code and creates its session in one transaction.
    /// A failed client insert leaves the code reusable.
    pub async fn redeem_pairing_token(
        &self,
        token_hash: &str,
        now_ms: i64,
        client: NewAuthClient,
    ) -> Result<Option<(AuthPairingTokenRecord, AuthClientRecord)>, CoreError> {
        let is_peer = client.client_surface == "peer";
        if is_peer != client.mcp_access_json.is_some() {
            return Err(CoreError::InvalidInput(
                "pairing grant must match client surface".to_string(),
            ));
        }
        let mut tx = match self.db().writer().begin().await {
            Ok(tx) => tx,
            Err(err) => return Err(db_err("begin pairing token redemption", err)),
        };
        let query = format!(
            "UPDATE auth_pairing_tokens SET use_count = use_count + 1 \
             WHERE token_hash = ? AND client_kind = ? AND peer_access_json IS ? \
               AND use_count < max_uses AND revoked_at_ms IS NULL AND expires_at_ms > ? \
             RETURNING {PAIRING_TOKEN_COLUMNS}"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(token_hash)
            .bind(if is_peer { "peer_link" } else { "client" })
            .bind(&client.mcp_access_json)
            .bind(now_ms)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Ok(None),
            Err(err) => return Err(db_err("consume pairing token", err)),
        };
        let pairing = match row_to_pairing_token(&row) {
            Ok(pairing) => pairing,
            Err(err) => return Err(err),
        };
        let client = match insert_auth_client(&mut tx, client).await {
            Ok(client) => client,
            Err(err) => return Err(err),
        };
        match tx.commit().await {
            Ok(()) => Ok(Some((pairing, client))),
            Err(err) => Err(db_err("commit pairing token redemption", err)),
        }
    }

    /// Looks up an active (unrevoked, unexpired) client session by its SHA-256 hex token hash.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read or decode the row.
    pub async fn find_active_auth_client_by_hash(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<Option<AuthClientRecord>, CoreError> {
        let query = format!(
            "SELECT {AUTH_CLIENT_COLUMNS} FROM auth_clients \
             WHERE token_hash = ? \
               AND revoked_at_ms IS NULL \
               AND (expires_at_ms IS NULL OR expires_at_ms > ?)"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(token_hash)
            .bind(now_ms)
            .fetch_optional(self.db().reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("find active auth_clients by hash", err)),
        };
        match row {
            Some(row) => match row_to_auth_client(&row) {
                Ok(record) => Ok(Some(record)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Looks up an active (unrevoked, unexpired) generic client session by its session `id`.
    /// The WebSocket ticket path uses this lookup and cannot resolve peer IDs.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read or decode the row.
    pub async fn find_active_auth_client_by_id(
        &self,
        id: &str,
        now_ms: i64,
    ) -> Result<Option<AuthClientRecord>, CoreError> {
        self.find_active_client_by_id(id, now_ms, false).await
    }

    /// Rechecks an active peer session for request and stream registrations.
    pub async fn find_active_peer_client_by_id(
        &self,
        id: &str,
        now_ms: i64,
    ) -> Result<Option<AuthClientRecord>, CoreError> {
        self.find_active_client_by_id(id, now_ms, true).await
    }

    async fn find_active_client_by_id(
        &self,
        id: &str,
        now_ms: i64,
        is_peer: bool,
    ) -> Result<Option<AuthClientRecord>, CoreError> {
        let query = format!(
            "SELECT {AUTH_CLIENT_COLUMNS} FROM auth_clients \
             WHERE id = ? AND (client_surface = 'peer') = ? \
               AND revoked_at_ms IS NULL \
               AND (expires_at_ms IS NULL OR expires_at_ms > ?)"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(id)
            .bind(is_peer)
            .bind(now_ms)
            .fetch_optional(self.db().reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("find active auth_clients by id", err)),
        };
        match row {
            Some(row) => match row_to_auth_client(&row) {
                Ok(record) => Ok(Some(record)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Lists all active (unrevoked, unexpired) client sessions, newest first.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read or decode rows.
    pub async fn list_active_auth_clients(
        &self,
        now_ms: i64,
    ) -> Result<Vec<AuthClientRecord>, CoreError> {
        let query = format!(
            "SELECT {AUTH_CLIENT_COLUMNS} FROM auth_clients \
             WHERE revoked_at_ms IS NULL \
               AND (expires_at_ms IS NULL OR expires_at_ms > ?) \
             ORDER BY created_at_ms DESC"
        );
        let rows = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(now_ms)
            .fetch_all(self.db().reader())
            .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list active auth_clients", err)),
        };
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_auth_client(row) {
                Ok(record) => records.push(record),
                Err(err) => return Err(err),
            }
        }
        Ok(records)
    }

    /// Marks the client session with `id` revoked if it has not already been revoked.
    /// Returns `true` if a row was updated.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to update the row.
    pub async fn revoke_auth_client(&self, id: &str, now_ms: i64) -> Result<bool, CoreError> {
        match sqlx::query(
            "UPDATE auth_clients \
             SET revoked_at_ms = ? \
             WHERE id = ? AND revoked_at_ms IS NULL",
        )
        .bind(now_ms)
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() > 0),
            Err(err) => Err(db_err("revoke auth_clients", err)),
        }
    }

    /// Revokes every unrevoked client session except `keep_id` (when `Some`), returning the
    /// revoked session IDs so callers can immediately close their live sockets and broadcast
    /// removal events.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to update or return the rows.
    pub async fn revoke_all_auth_clients_except(
        &self,
        keep_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<String>, CoreError> {
        let rows = match keep_id {
            Some(excluded_id) => {
                match sqlx::query(
                    "UPDATE auth_clients \
                     SET revoked_at_ms = ? \
                     WHERE revoked_at_ms IS NULL \
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?) \
                       AND id != ? \
                     RETURNING id",
                )
                .bind(now_ms)
                .bind(now_ms)
                .bind(excluded_id)
                .fetch_all(self.db().writer())
                .await
                {
                    Ok(rows) => rows,
                    Err(err) => return Err(db_err("revoke other auth_clients", err)),
                }
            }
            None => {
                match sqlx::query(
                    "UPDATE auth_clients \
                     SET revoked_at_ms = ? \
                     WHERE revoked_at_ms IS NULL \
                       AND (expires_at_ms IS NULL OR expires_at_ms > ?) \
                     RETURNING id",
                )
                .bind(now_ms)
                .bind(now_ms)
                .fetch_all(self.db().writer())
                .await
                {
                    Ok(rows) => rows,
                    Err(err) => return Err(db_err("revoke all auth_clients", err)),
                }
            }
        };

        let mut revoked_ids = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_str(row, "id") {
                Ok(id) => revoked_ids.push(id),
                Err(err) => return Err(err),
            }
        }
        Ok(revoked_ids)
    }

    /// Updates `last_seen_at_ms` for an unrevoked client session.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to update the row.
    pub async fn touch_auth_client_last_seen(
        &self,
        id: &str,
        seen_at_ms: i64,
    ) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query(
            "UPDATE auth_clients \
             SET last_seen_at_ms = ? \
             WHERE id = ? AND revoked_at_ms IS NULL",
        )
        .bind(seen_at_ms)
        .bind(id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("touch auth_clients last_seen_at_ms", err));
        }
        Ok(())
    }

    /// Atomically registers or replaces one platform token for an active client. Returns `None`
    /// when the client is revoked, expired, or absent.
    pub async fn register_push_token(
        &self,
        input: NewPushTokenRegistration,
    ) -> Result<Option<PushTokenRegistration>, CoreError> {
        let query = format!(
            "INSERT INTO push_token_registrations (id, client_id, platform, token, label, generation, created_at_ms, updated_at_ms) \
             SELECT ?, id, ?, ?, ?, 1, ?, ? FROM auth_clients WHERE id = ? AND revoked_at_ms IS NULL \
               AND (expires_at_ms IS NULL OR expires_at_ms > ?) \
             ON CONFLICT(client_id, platform) DO UPDATE SET token = excluded.token, label = excluded.label, \
               generation = push_token_registrations.generation + 1, updated_at_ms = excluded.updated_at_ms \
             RETURNING {PUSH_TOKEN_COLUMNS}"
        );
        let row = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(input.id)
            .bind(input.platform)
            .bind(input.token)
            .bind(input.label)
            .bind(input.now_ms)
            .bind(input.now_ms)
            .bind(input.client_id)
            .bind(input.now_ms)
            .fetch_optional(self.db().writer())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("register push token", err)),
        };
        match row {
            Some(row) => match row_to_push_token(&row) {
                Ok(registration) => Ok(Some(registration)),
                Err(err) => Err(err),
            },
            None => Ok(None),
        }
    }

    /// Unregisters one platform token owned by an active client.
    pub async fn unregister_push_token(
        &self,
        client_id: &str,
        platform: &str,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query(
            "DELETE FROM push_token_registrations WHERE client_id = ? AND platform = ? \
             AND EXISTS (SELECT 1 FROM auth_clients WHERE id = ? AND revoked_at_ms IS NULL \
               AND (expires_at_ms IS NULL OR expires_at_ms > ?))",
        )
        .bind(client_id)
        .bind(platform)
        .bind(client_id)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() > 0),
            Err(err) => Err(db_err("unregister push token", err)),
        }
    }

    /// Lists registrations whose paired clients are active and unexpired.
    pub async fn list_active_push_tokens(
        &self,
        now_ms: i64,
    ) -> Result<Vec<PushTokenRegistration>, CoreError> {
        let query = format!(
            "SELECT {PUSH_TOKEN_COLUMNS} FROM push_token_registrations p
             WHERE EXISTS (SELECT 1 FROM auth_clients c WHERE c.id = p.client_id
               AND c.revoked_at_ms IS NULL AND (c.expires_at_ms IS NULL OR c.expires_at_ms > ?))
             ORDER BY p.created_at_ms ASC"
        );
        let rows = match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(now_ms)
            .fetch_all(self.db().reader())
            .await
        {
            Ok(rows) => rows,
            Err(err) => return Err(db_err("list active push tokens", err)),
        };
        let mut registrations = Vec::with_capacity(rows.len());
        for row in &rows {
            match row_to_push_token(row) {
                Ok(registration) => registrations.push(registration),
                Err(err) => return Err(err),
            }
        }
        Ok(registrations)
    }

    /// Rechecks a registration immediately before each delivery attempt.
    pub async fn is_active_push_token_registration(
        &self,
        id: &str,
        generation: i64,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS(SELECT 1 FROM push_token_registrations p JOIN auth_clients c ON c.id = p.client_id \
             WHERE p.id = ? AND p.generation = ? AND c.revoked_at_ms IS NULL \
               AND (c.expires_at_ms IS NULL OR c.expires_at_ms > ?))",
        )
        .bind(id)
        .bind(generation)
        .bind(now_ms)
        .fetch_one(self.db().reader())
        .await
        {
            Ok(found) => Ok(found != 0),
            Err(err) => Err(db_err("check active push token registration", err)),
        }
    }

    /// Removes a registration only if it is still the generation that failed delivery.
    pub async fn remove_push_token_if_generation(
        &self,
        id: &str,
        generation: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query("DELETE FROM push_token_registrations WHERE id = ? AND generation = ?")
            .bind(id)
            .bind(generation)
            .execute(self.db().writer())
            .await
        {
            Ok(done) => Ok(done.rows_affected() > 0),
            Err(err) => Err(db_err("remove invalid push token", err)),
        }
    }

    /// Registers a Live Activity for an existing thread, returning false for an inactive client.
    /// Returns `CoreError::NotFound` when the thread is missing.
    pub async fn register_live_activity(
        &self,
        client_id: &str,
        thread_id: &str,
        activity_token: &str,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        match sqlx::query(
            "INSERT INTO live_activity_registrations
               (id, client_id, thread_id, activity_token, created_at_ms, updated_at_ms)
             SELECT ?, id, ?, ?, ?, ? FROM auth_clients WHERE id = ? AND revoked_at_ms IS NULL
               AND (expires_at_ms IS NULL OR expires_at_ms > ?)
             ON CONFLICT(client_id, thread_id) DO UPDATE SET
               id = CASE WHEN activity_token <> excluded.activity_token THEN excluded.id ELSE id END,
               last_status = CASE WHEN activity_token <> excluded.activity_token THEN NULL ELSE last_status END,
               activity_token = excluded.activity_token,
               updated_at_ms = excluded.updated_at_ms",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(thread_id)
        .bind(activity_token)
        .bind(now_ms)
        .bind(now_ms)
        .bind(client_id)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(done) => Ok(done.rows_affected() > 0),
            // The client comes from the SELECT, so the only missing reference can be the thread.
            Err(sqlx::Error::Database(err)) if err.is_foreign_key_violation() => {
                Err(CoreError::NotFound(format!("thread '{thread_id}'")))
            }
            Err(err) => Err(db_err("register live activity", err)),
        }
    }

    /// Removes the registration owned by the given client for this thread, if any.
    pub async fn unregister_live_activity(
        &self,
        client_id: &str,
        thread_id: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM live_activity_registrations WHERE client_id = ? AND thread_id = ?")
            .bind(client_id)
            .bind(thread_id)
            .execute(self.db().writer())
            .await
            .map(|_| ())
            .map_err(|err| db_err("unregister live activity", err))
    }

    /// Lists current registrations for the thread whose clients are active and unexpired.
    pub async fn list_active_live_activities(
        &self,
        thread_id: &str,
        now_ms: i64,
    ) -> Result<Vec<LiveActivityRegistration>, CoreError> {
        sqlx::query_as::<_, LiveActivityRegistration>(
            "SELECT r.id, r.activity_token, r.last_status, p.token AS fcm_token,
                    p.id AS push_id, p.generation AS push_generation
             FROM live_activity_registrations r
             JOIN auth_clients c ON c.id = r.client_id
             LEFT JOIN push_token_registrations p ON r.activity_token GLOB 'fcm:*'
               AND p.client_id = r.client_id AND p.platform = 'fcm'
             WHERE r.thread_id = ?
               AND c.revoked_at_ms IS NULL AND (c.expires_at_ms IS NULL OR c.expires_at_ms > ?)",
        )
        .bind(thread_id)
        .bind(now_ms)
        .fetch_all(self.db().reader())
        .await
        .map_err(|err| db_err("list active live activities", err))
    }

    /// Checks that this generation still exists and belongs to an active, unexpired client.
    pub async fn is_active_live_activity_registration(
        &self,
        registration_id: &str,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM live_activity_registrations r
             JOIN auth_clients c ON c.id = r.client_id WHERE r.id = ?
               AND c.revoked_at_ms IS NULL AND (c.expires_at_ms IS NULL OR c.expires_at_ms > ?))",
        )
        .bind(registration_id)
        .bind(now_ms)
        .fetch_one(self.db().reader())
        .await
        .map_err(|err| db_err("check active live activity registration", err))
    }

    /// Removes the specified generation if it still exists, returning whether it was removed.
    pub async fn remove_live_activity_registration(
        &self,
        registration_id: &str,
    ) -> Result<bool, CoreError> {
        sqlx::query("DELETE FROM live_activity_registrations WHERE id = ?")
            .bind(registration_id)
            .execute(self.db().writer())
            .await
            .map(|done| done.rows_affected() > 0)
            .map_err(|err| db_err("remove live activity registration", err))
    }

    /// Records an accepted status for this generation, doing nothing if it was replaced or removed.
    pub async fn record_live_activity_status(
        &self,
        registration_id: &str,
        status: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("UPDATE live_activity_registrations SET last_status = ? WHERE id = ?")
            .bind(status)
            .bind(registration_id)
            .execute(self.db().writer())
            .await
            .map(|_| ())
            .map_err(|err| db_err("record live activity status", err))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use tempfile::TempDir;

    use crate::{CoreDb, CoreStore, NewAuthClient, NewAuthPairingToken, NewPushTokenRegistration};

    fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
        match res {
            Ok(val) => val,
            Err(err) => panic!("{ctx}: {err:?}"),
        }
    }

    fn some_or_panic<T>(opt: Option<T>, ctx: &str) -> T {
        match opt {
            Some(val) => val,
            None => panic!("{ctx}: unexpected None"),
        }
    }

    #[tokio::test]
    async fn pairing_token_lifecycle_enforces_expiry_revocation_and_atomic_max_uses() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));
        let now_ms = 1_700_000_000_000i64;

        let created = ok_or_panic(
            store
                .insert_auth_pairing_token(NewAuthPairingToken {
                    id: "pair-1".to_string(),
                    token_hash: "hash-pair-1".to_string(),
                    label: "Laptop".to_string(),
                    scopes_json: r#"["orchestration:read"]"#.to_string(),
                    client_kind: "client".to_string(),
                    peer_access_json: None,
                    max_uses: 1,
                    expires_at_ms: now_ms + 60_000,
                    created_at_ms: now_ms,
                })
                .await,
            "insert pair-1",
        );
        assert_eq!(created.use_count, 0);

        // Active lookup succeeds before expiry.
        let found = ok_or_panic(
            store
                .find_active_auth_pairing_token_by_hash("hash-pair-1", now_ms + 1_000)
                .await,
            "find active",
        );
        assert_eq!(found, Some(created.clone()));

        // Lookup past expiry returns None.
        let expired = ok_or_panic(
            store
                .find_active_auth_pairing_token_by_hash("hash-pair-1", now_ms + 60_000)
                .await,
            "find expired",
        );
        assert!(expired.is_none());

        // Atomic consume succeeds once and increments use_count, then fails on replay.
        let consumed = some_or_panic(
            ok_or_panic(
                store
                    .consume_auth_pairing_token_by_hash("hash-pair-1", now_ms + 1_000)
                    .await,
                "consume once",
            ),
            "expected pairing token",
        );
        assert_eq!(consumed.use_count, 1);

        let replay = ok_or_panic(
            store
                .consume_auth_pairing_token_by_hash("hash-pair-1", now_ms + 1_001)
                .await,
            "consume replay",
        );
        assert!(replay.is_none());

        // Active listing excludes exhausted, expired, and revoked tokens.
        let _second = ok_or_panic(
            store
                .insert_auth_pairing_token(NewAuthPairingToken {
                    id: "pair-2".to_string(),
                    token_hash: "hash-pair-2".to_string(),
                    label: "Phone".to_string(),
                    scopes_json: r#"["orchestration:read"]"#.to_string(),
                    client_kind: "client".to_string(),
                    peer_access_json: None,
                    max_uses: 2,
                    expires_at_ms: now_ms + 60_000,
                    created_at_ms: now_ms + 10,
                })
                .await,
            "insert pair-2",
        );
        let active = ok_or_panic(
            store.list_active_auth_pairing_tokens(now_ms + 1_000).await,
            "list active",
        );
        assert_eq!(active.len(), 1);
        assert_eq!(active.first().map(|item| item.id.as_str()), Some("pair-2"));

        let revoked_first = ok_or_panic(
            store
                .revoke_auth_pairing_token("pair-2", now_ms + 2_000)
                .await,
            "revoke pair-2",
        );
        assert!(revoked_first);
        let revoked_again = ok_or_panic(
            store
                .revoke_auth_pairing_token("pair-2", now_ms + 2_001)
                .await,
            "revoke pair-2 twice",
        );
        assert!(!revoked_again);

        let after_revoke = ok_or_panic(
            store
                .consume_auth_pairing_token_by_hash("hash-pair-2", now_ms + 2_002)
                .await,
            "consume revoked",
        );
        assert!(after_revoke.is_none());
    }

    #[tokio::test]
    async fn auth_client_lifecycle_supports_lookup_touch_revoke_and_revoke_others() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));
        let now_ms = 1_700_000_000_000i64;

        let client_a = ok_or_panic(
            store
                .insert_auth_client(NewAuthClient {
                    id: "client-a".to_string(),
                    label: "Desktop".to_string(),
                    client_surface: "desktop".to_string(),
                    token_hash: "hash-a".to_string(),
                    scopes_json: r#"["orchestration:read","access:write"]"#.to_string(),
                    peer_environment_id: None,
                    mcp_access_json: None,
                    created_at_ms: now_ms,
                    expires_at_ms: Some(now_ms + 100_000),
                })
                .await,
            "insert client-a",
        );
        let _client_b = ok_or_panic(
            store
                .insert_auth_client(NewAuthClient {
                    id: "client-b".to_string(),
                    label: "Browser".to_string(),
                    client_surface: "web".to_string(),
                    token_hash: "hash-b".to_string(),
                    scopes_json: r#"["orchestration:read"]"#.to_string(),
                    peer_environment_id: None,
                    mcp_access_json: None,
                    created_at_ms: now_ms + 10,
                    expires_at_ms: Some(now_ms + 100_000),
                })
                .await,
            "insert client-b",
        );
        let _client_expired = ok_or_panic(
            store
                .insert_auth_client(NewAuthClient {
                    id: "client-expired".to_string(),
                    label: "Old".to_string(),
                    client_surface: "web".to_string(),
                    token_hash: "hash-exp".to_string(),
                    scopes_json: r#"["orchestration:read"]"#.to_string(),
                    peer_environment_id: None,
                    mcp_access_json: None,
                    created_at_ms: now_ms - 10_000,
                    expires_at_ms: Some(now_ms - 1),
                })
                .await,
            "insert client-expired",
        );

        let found = ok_or_panic(
            store
                .find_active_auth_client_by_hash("hash-a", now_ms + 500)
                .await,
            "find client-a",
        );
        assert_eq!(found, Some(client_a));

        let found_expired = ok_or_panic(
            store
                .find_active_auth_client_by_hash("hash-exp", now_ms + 500)
                .await,
            "find expired",
        );
        assert!(found_expired.is_none());

        ok_or_panic(
            store
                .touch_auth_client_last_seen("client-a", now_ms + 1_500)
                .await,
            "touch last_seen",
        );
        let touched = some_or_panic(
            ok_or_panic(
                store
                    .find_active_auth_client_by_id("client-a", now_ms + 1_600)
                    .await,
                "find by id",
            ),
            "expected client-a",
        );
        assert_eq!(touched.last_seen_at_ms, Some(now_ms + 1_500));

        let active = ok_or_panic(
            store.list_active_auth_clients(now_ms + 1_600).await,
            "list active clients",
        );
        assert_eq!(active.len(), 2);

        // Revoke all active clients except client-a should revoke only client-b.
        let revoked_ids = ok_or_panic(
            store
                .revoke_all_auth_clients_except(Some("client-a"), now_ms + 2_000)
                .await,
            "revoke others",
        );
        assert_eq!(revoked_ids, vec!["client-b".to_string()]);

        let remaining = ok_or_panic(
            store.list_active_auth_clients(now_ms + 2_001).await,
            "list remaining",
        );
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            remaining.first().map(|item| item.id.as_str()),
            Some("client-a")
        );

        let revoked_a = ok_or_panic(
            store.revoke_auth_client("client-a", now_ms + 3_000).await,
            "revoke client-a",
        );
        assert!(revoked_a);
        assert!(
            ok_or_panic(
                store
                    .find_active_auth_client_by_hash("hash-a", now_ms + 3_001)
                    .await,
                "find revoked client-a"
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn push_token_replacement_is_generation_guarded_and_revoke_cleans_up() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));
        let now_ms = 1_700_000_000_000i64;
        let client = ok_or_panic(
            store
                .insert_auth_client(NewAuthClient {
                    id: "push-client".to_string(),
                    label: "Phone".to_string(),
                    client_surface: "mobile-app".to_string(),
                    token_hash: "hash-push".to_string(),
                    scopes_json: r#"["access:read"]"#.to_string(),
                    peer_environment_id: None,
                    mcp_access_json: None,
                    created_at_ms: now_ms,
                    expires_at_ms: None,
                })
                .await,
            "insert client",
        );
        let first = some_or_panic(
            ok_or_panic(
                store
                    .register_push_token(NewPushTokenRegistration {
                        id: "registration-1".to_string(),
                        client_id: client.id.clone(),
                        platform: "apns".to_string(),
                        token: "token-old".to_string(),
                        label: Some("old".to_string()),
                        now_ms,
                    })
                    .await,
                "register initial token",
            ),
            "initial registration",
        );
        let replaced = some_or_panic(
            ok_or_panic(
                store
                    .register_push_token(NewPushTokenRegistration {
                        id: "registration-2".to_string(),
                        client_id: client.id.clone(),
                        platform: "apns".to_string(),
                        token: "token-new".to_string(),
                        label: None,
                        now_ms: now_ms + 1,
                    })
                    .await,
                "replace token",
            ),
            "replacement registration",
        );
        assert_eq!(replaced.token, "token-new");
        assert_eq!(replaced.generation, first.generation + 1);
        assert!(!ok_or_panic(
            store
                .is_active_push_token_registration(&first.id, first.generation, now_ms + 2)
                .await,
            "old generation check"
        ));
        assert!(ok_or_panic(
            store
                .is_active_push_token_registration(&replaced.id, replaced.generation, now_ms + 2)
                .await,
            "current generation check"
        ));
        assert!(!ok_or_panic(
            store
                .remove_push_token_if_generation(&replaced.id, first.generation)
                .await,
            "stale invalid removal"
        ));
        assert_eq!(
            ok_or_panic(
                store.list_active_push_tokens(now_ms + 2).await,
                "list tokens"
            )
            .len(),
            1
        );
        assert!(ok_or_panic(
            store.revoke_auth_client(&client.id, now_ms + 3).await,
            "revoke client"
        ));
        assert_eq!(
            ok_or_panic(
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM push_token_registrations")
                    .fetch_one(store.db().reader())
                    .await,
                "count persisted tokens after revoke",
            ),
            0
        );
        assert!(
            ok_or_panic(
                store
                    .register_push_token(NewPushTokenRegistration {
                        id: "registration-3".to_string(),
                        client_id: client.id,
                        platform: "fcm".to_string(),
                        token: "token-after-revoke".to_string(),
                        label: None,
                        now_ms: now_ms + 4,
                    })
                    .await,
                "register revoked client"
            )
            .is_none()
        );
    }
}
