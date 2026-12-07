//! Persisted singleton identity (`environment_meta`) for a KingsCode daemon instance.

use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_str};

const FALLBACK_ENVIRONMENT_LABEL: &str = "KingsCode";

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

/// Persisted singleton identity for a KingsCode daemon environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentMeta {
    pub environment_id: String,
    pub label: String,
    pub machine_kind: String,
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
    Ok(EnvironmentMeta {
        environment_id,
        label,
        machine_kind,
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
        let existing = match sqlx::query(
            "SELECT environment_id, label, machine_kind FROM environment_meta WHERE id = 1",
        )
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
        let persisted = match sqlx::query(
            "SELECT environment_id, label, machine_kind FROM environment_meta WHERE id = 1",
        )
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
    }
}
