//! Persisted singleton identity (`environment_meta`) for a KingsCode daemon instance.

use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_i64, row_str};

const FALLBACK_ENVIRONMENT_LABEL: &str = "KingsCode";
const ENVIRONMENT_META_COLUMNS: &str = "environment_id, label, machine_kind, exposure_mode, \
                                        bind_host, bind_port, tailscale_serve_enabled, \
                                        allowed_origins_json";

/// Machine classification persisted in `environment_meta.machine_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineKind {
    Desktop,
    Server,
}

impl MachineKind {
    /// Returns the database and wire representation (`"desktop"` or `"server"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
        }
    }
}

/// Persisted singleton identity and network exposure settings for a KingsCode daemon environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentMeta {
    pub environment_id: String,
    pub label: String,
    pub machine_kind: String,
    pub exposure_mode: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub tailscale_serve_enabled: bool,
    pub allowed_origins: Vec<String>,
}

fn is_valid_exposure_mode(mode: &str) -> bool {
    matches!(mode, "local-only" | "lan" | "remote-reachable")
}

fn row_to_environment_meta(row: &SqliteRow) -> Result<EnvironmentMeta, CoreError> {
    let environment_id = match row_str(row, "environment_id") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let label = match row_str(row, "label") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let machine_kind = match row_str(row, "machine_kind") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let exposure_mode = match row_str(row, "exposure_mode") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bind_host = match row_str(row, "bind_host") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bind_port_raw = match row_i64(row, "bind_port") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let bind_port = match u16::try_from(bind_port_raw) {
        Ok(port) => port,
        Err(_) => 0,
    };
    let tailscale_raw = match row_i64(row, "tailscale_serve_enabled") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let allowed_origins_json = match row_str(row, "allowed_origins_json") {
        Ok(value) => value,
        Err(err) => return Err(err),
    };
    let allowed_origins = match serde_json::from_str::<Vec<String>>(&allowed_origins_json) {
        Ok(origins) => origins,
        Err(_) => Vec::new(),
    };
    Ok(EnvironmentMeta {
        environment_id,
        label,
        machine_kind,
        exposure_mode,
        bind_host,
        bind_port,
        tailscale_serve_enabled: tailscale_raw != 0,
        allowed_origins,
    })
}

impl CoreStore {
    /// Loads the singleton `environment_meta` row, creating it once with a fresh UUID v4
    /// and the supplied defaults when missing. Existing rows are returned unchanged.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read or insert the row.
    pub async fn load_or_create_environment_meta(
        &self,
        default_label: &str,
        default_machine_kind: MachineKind,
    ) -> Result<EnvironmentMeta, CoreError> {
        let select_sql =
            format!("SELECT {ENVIRONMENT_META_COLUMNS} FROM environment_meta WHERE id = 1");
        let existing = match sqlx::query(sqlx::AssertSqlSafe(select_sql.clone()))
            .fetch_optional(self.db().reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("read environment_meta", err)),
        };
        if let Some(row) = existing {
            return row_to_environment_meta(&row);
        }

        let trimmed = default_label.trim();
        let label = if trimmed.is_empty() {
            FALLBACK_ENVIRONMENT_LABEL
        } else {
            trimmed
        };
        let environment_id = Uuid::new_v4().to_string();
        let now_ms = now_epoch_ms();

        // `INSERT OR IGNORE` keeps existing rows untouched even under concurrent first-boot callers.
        if let Err(err) = sqlx::query(
            "INSERT OR IGNORE INTO environment_meta \
             (id, environment_id, label, machine_kind, created_at_ms, updated_at_ms) \
             VALUES (1, ?, ?, ?, ?, ?)",
        )
        .bind(&environment_id)
        .bind(label)
        .bind(default_machine_kind.as_str())
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("insert environment_meta", err));
        }

        // Read back from the writer connection so we see the winning row immediately.
        let persisted = match sqlx::query(sqlx::AssertSqlSafe(select_sql.clone()))
            .fetch_optional(self.db().writer())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(db_err("reload environment_meta", err)),
        };
        match persisted {
            Some(row) => row_to_environment_meta(&row),
            None => Err(CoreError::Database(
                "environment_meta row missing after insert".to_string(),
            )),
        }
    }

    /// Loads the persisted PKCS#8 peer identity, if one has been initialized.
    ///
    /// # Errors
    /// Returns `CoreError::Database` if SQLite fails to read the identity.
    pub async fn load_peer_identity_pkcs8(&self) -> Result<Option<Vec<u8>>, CoreError> {
        sqlx::query_scalar::<_, Option<Vec<u8>>>(
            "SELECT peer_identity_pkcs8 FROM environment_meta WHERE id = 1",
        )
        .fetch_optional(self.db().reader())
        .await
        .map(Option::flatten)
        .map_err(|err| db_err("load peer identity", err))
    }

    /// Initializes the peer identity on the existing environment row and returns the
    /// persisted bytes. Concurrent callers all receive the first successfully stored identity.
    ///
    /// # Errors
    /// Returns `CoreError::NotFound` if the environment row is missing or
    /// `CoreError::Database` if SQLite fails to store or read the identity.
    pub async fn initialize_peer_identity_pkcs8(&self, pkcs8: &[u8]) -> Result<Vec<u8>, CoreError> {
        if let Err(err) = sqlx::query(
            "UPDATE environment_meta SET peer_identity_pkcs8 = ? \
             WHERE id = 1 AND peer_identity_pkcs8 IS NULL",
        )
        .bind(pkcs8)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("initialize peer identity", err));
        }

        // Read from the writer after the conditional update so both callers see the stored winner.
        match sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT peer_identity_pkcs8 FROM environment_meta WHERE id = 1",
        )
        .fetch_optional(self.db().writer())
        .await
        {
            Ok(Some(persisted)) => Ok(persisted),
            Ok(None) => Err(CoreError::NotFound(
                "environment_meta row does not exist".to_string(),
            )),
            Err(err) => Err(db_err("read initialized peer identity", err)),
        }
    }

    /// Persists the daemon's network exposure mode, bind host, and bind port.
    ///
    /// # Errors
    /// Returns `CoreError::InvalidInput` if `exposure_mode` is not one of `"local-only"`,
    /// `"lan"`, or `"remote-reachable"`, `CoreError::NotFound` if `environment_meta` has not
    /// been initialized yet, or `CoreError::Database` on SQLite failure.
    pub async fn update_environment_exposure_mode(
        &self,
        exposure_mode: &str,
        bind_host: &str,
        bind_port: u16,
    ) -> Result<(), CoreError> {
        if !is_valid_exposure_mode(exposure_mode) {
            return Err(CoreError::InvalidInput(format!(
                "invalid exposure_mode '{exposure_mode}'"
            )));
        }
        let host = bind_host.trim();
        if host.is_empty() {
            return Err(CoreError::InvalidInput(
                "bind_host cannot be empty".to_string(),
            ));
        }
        let now_ms = now_epoch_ms();
        let result = match sqlx::query(
            "UPDATE environment_meta \
             SET exposure_mode = ?, bind_host = ?, bind_port = ?, updated_at_ms = ? \
             WHERE id = 1",
        )
        .bind(exposure_mode)
        .bind(host)
        .bind(i64::from(bind_port))
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("update environment_meta exposure_mode", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(
                "environment_meta row does not exist".to_string(),
            ));
        }
        Ok(())
    }

    /// Persists the daemon's configured LAN bind port.
    ///
    /// # Errors
    /// Returns `CoreError::NotFound` if `environment_meta` has not been initialized yet,
    /// or `CoreError::Database` on SQLite failure.
    pub async fn update_environment_bind_port(&self, bind_port: u16) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let result = match sqlx::query(
            "UPDATE environment_meta SET bind_port = ?, updated_at_ms = ? WHERE id = 1",
        )
        .bind(i64::from(bind_port))
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("update environment_meta bind_port", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(
                "environment_meta row does not exist".to_string(),
            ));
        }
        Ok(())
    }

    /// Persists whether Tailscale Serve is enabled for this daemon environment.
    ///
    /// # Errors
    /// Returns `CoreError::NotFound` if `environment_meta` has not been initialized yet,
    /// or `CoreError::Database` on SQLite failure.
    pub async fn update_environment_tailscale_serve(&self, enabled: bool) -> Result<(), CoreError> {
        let now_ms = now_epoch_ms();
        let enabled_flag: i64 = if enabled { 1 } else { 0 };
        let result = match sqlx::query(
            "UPDATE environment_meta \
             SET tailscale_serve_enabled = ?, updated_at_ms = ? \
             WHERE id = 1",
        )
        .bind(enabled_flag)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(res) => res,
            Err(err) => {
                return Err(db_err(
                    "update environment_meta tailscale_serve_enabled",
                    err,
                ));
            }
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(
                "environment_meta row does not exist".to_string(),
            ));
        }
        Ok(())
    }

    /// Persists user-configured additional allowed browser origins as JSON.
    ///
    /// # Errors
    /// Returns `CoreError::Serialization` if the origins cannot be serialized,
    /// `CoreError::NotFound` if `environment_meta` has not been initialized yet,
    /// or `CoreError::Database` on SQLite failure.
    pub async fn update_environment_allowed_origins(
        &self,
        allowed_origins: &[String],
    ) -> Result<(), CoreError> {
        let serialized = match serde_json::to_string(allowed_origins) {
            Ok(json) => json,
            Err(err) => return Err(CoreError::Serialization(err.to_string())),
        };
        let now_ms = now_epoch_ms();
        let result = match sqlx::query(
            "UPDATE environment_meta \
             SET allowed_origins_json = ?, updated_at_ms = ? \
             WHERE id = 1",
        )
        .bind(serialized)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            Ok(res) => res,
            Err(err) => return Err(db_err("update environment_meta allowed_origins_json", err)),
        };
        if result.rows_affected() == 0 {
            return Err(CoreError::NotFound(
                "environment_meta row does not exist".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use tempfile::TempDir;
    use uuid::{Uuid, Version};

    use crate::{CoreDb, CoreStore, MachineKind};

    fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
        match res {
            Ok(val) => val,
            Err(err) => panic!("{ctx}: {err:?}"),
        }
    }

    #[tokio::test]
    async fn load_or_create_environment_meta_creates_once_and_persists_without_overwriting() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));

        let created = ok_or_panic(
            store
                .load_or_create_environment_meta("My-Mac", MachineKind::Desktop)
                .await,
            "create environment_meta",
        );
        let parsed = ok_or_panic(Uuid::parse_str(&created.environment_id), "valid uuid");
        assert_eq!(parsed.get_version(), Some(Version::Random));
        assert_eq!(created.label, "My-Mac");
        assert_eq!(created.machine_kind, "desktop");

        // Subsequent calls with different defaults must return the existing row untouched.
        let second = ok_or_panic(
            store
                .load_or_create_environment_meta("Other-Host", MachineKind::Server)
                .await,
            "reload environment_meta",
        );
        assert_eq!(second, created);

        // Re-opening the database on the same directory preserves the exact identity.
        store.db().close().await;
        let reopened = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "reopen db"));
        let persisted = ok_or_panic(
            reopened
                .load_or_create_environment_meta("Different", MachineKind::Server)
                .await,
            "read reopened environment_meta",
        );
        assert_eq!(persisted, created);
    }

    #[tokio::test]
    async fn peer_identity_initializes_once_and_survives_reopen() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));
        ok_or_panic(
            store
                .load_or_create_environment_meta("Test", MachineKind::Desktop)
                .await,
            "create environment_meta",
        );
        assert!(matches!(store.load_peer_identity_pkcs8().await, Ok(None)));

        let (first, second) = tokio::join!(
            store.initialize_peer_identity_pkcs8(b"first"),
            store.initialize_peer_identity_pkcs8(b"second"),
        );
        let winner = ok_or_panic(first, "initialize first candidate");
        assert!(winner.as_slice() == b"first" || winner.as_slice() == b"second");
        assert!(ok_or_panic(second, "initialize second candidate") == winner);

        store.db().close().await;
        let reopened = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "reopen db"));
        assert!(matches!(
            reopened.load_peer_identity_pkcs8().await,
            Ok(Some(persisted)) if persisted == winner
        ));
    }

    #[tokio::test]
    async fn load_or_create_environment_meta_falls_back_on_blank_label() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));

        let created = ok_or_panic(
            store
                .load_or_create_environment_meta("   ", MachineKind::Server)
                .await,
            "create environment_meta with blank label",
        );
        assert_eq!(created.label, "KingsCode");
        assert_eq!(created.machine_kind, "server");
        assert_eq!(created.exposure_mode, "local-only");
        assert_eq!(created.bind_host, "127.0.0.1");
        assert_eq!(created.bind_port, 0);
        assert!(!created.tailscale_serve_enabled);
        assert!(created.allowed_origins.is_empty());
    }

    #[tokio::test]
    async fn exposure_persistence_helpers_update_columns_and_survive_reopen() {
        let dir = ok_or_panic(TempDir::new(), "tempdir");
        let store = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "open db"));

        let created = ok_or_panic(
            store
                .load_or_create_environment_meta("Workstation", MachineKind::Desktop)
                .await,
            "create environment_meta",
        );
        assert_eq!(created.exposure_mode, "local-only");

        let invalid_mode = store
            .update_environment_exposure_mode("wildcard", "0.0.0.0", 3773)
            .await;
        assert!(matches!(
            invalid_mode,
            Err(crate::CoreError::InvalidInput(_))
        ));

        ok_or_panic(
            store
                .update_environment_exposure_mode("lan", "0.0.0.0", 3773)
                .await,
            "update exposure_mode to lan",
        );
        ok_or_panic(
            store.update_environment_bind_port(4774).await,
            "update bind_port",
        );
        ok_or_panic(
            store.update_environment_tailscale_serve(true).await,
            "enable tailscale serve",
        );
        let origins = vec![
            "https://app.example.com".to_string(),
            "https://desk.tail.ts.net".to_string(),
        ];
        ok_or_panic(
            store.update_environment_allowed_origins(&origins).await,
            "update allowed_origins",
        );

        let updated = ok_or_panic(
            store
                .load_or_create_environment_meta("Ignored", MachineKind::Server)
                .await,
            "reload updated environment_meta",
        );
        assert_eq!(updated.exposure_mode, "lan");
        assert_eq!(updated.bind_host, "0.0.0.0");
        assert_eq!(updated.bind_port, 4774);
        assert!(updated.tailscale_serve_enabled);
        assert_eq!(updated.allowed_origins, origins);

        // Close and reopen SQLite to confirm persistence.
        store.db().close().await;
        let reopened = CoreStore::new(ok_or_panic(CoreDb::open(dir.path()).await, "reopen db"));
        let persisted = ok_or_panic(
            reopened
                .load_or_create_environment_meta("Ignored", MachineKind::Server)
                .await,
            "reload reopened environment_meta",
        );
        assert_eq!(persisted, updated);
    }
}
