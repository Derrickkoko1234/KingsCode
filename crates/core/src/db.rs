//! SQLite pool configuration with separate single-writer and multi-reader pools,
//! secure directory/file permissions, and WAL maintenance.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{ConnectOptions, Connection, SqlitePool};

use crate::CoreError;

pub const DB_FILENAME: &str = "kingscode.db";

/// Longest a write waits for the single writer connection. Healthy writes take milliseconds, so
/// a wait this long means something holds the writer; failing with a clear "database busy"
/// error (logged by `store::db_err`) beats waiting out the client's 30s RPC timeout, which is
/// also sqlx's default here.
const WRITER_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(15);
/// Statements slower than this are logged at `warn`, naming the SQL that held the database.
const SLOW_STATEMENT_THRESHOLD: Duration = Duration::from_secs(1);
/// Writer SQLite page cache budget (~16 MiB; negative value means KiB).
const SQLITE_WRITER_CACHE_SIZE_PRAGMA: &str = "-16000";
/// Reader SQLite page cache budget (~4 MiB per connection x 4 readers = ~16 MiB; negative value means KiB).
const SQLITE_READER_CACHE_SIZE_PRAGMA: &str = "-4000";
/// Store SQLite temporary tables and sort buffers in memory.
const SQLITE_TEMP_STORE_PRAGMA: &str = "MEMORY";
/// Memory-mapped I/O window per connection (64 MiB).
const SQLITE_MMAP_SIZE_PRAGMA: &str = "67108864";

/// Holds separated SQLite writer (`max_connections = 1`) and reader pools.
#[derive(Clone)]
pub struct CoreDb {
    writer: SqlitePool,
    reader: SqlitePool,
    data_dir: PathBuf,
    db_path: PathBuf,
    blobs_dir: PathBuf,
}

pub(crate) fn ensure_dir_0700(path: &Path) -> Result<(), CoreError> {
    if !path.exists()
        && let Err(err) = fs::create_dir_all(path)
    {
        return Err(CoreError::Io(format!(
            "failed to create directory {}: {err}",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o700)) {
            return Err(CoreError::Io(format!(
                "failed to set 0700 permissions on {}: {err}",
                path.display()
            )));
        }
    }
    Ok(())
}

pub(crate) fn ensure_file_0600(path: &Path) -> Result<(), CoreError> {
    #[cfg(unix)]
    if path.exists() {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
            return Err(CoreError::Io(format!(
                "failed to set 0600 permissions on {}: {err}",
                path.display()
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

impl CoreDb {
    /// Opens SQLite under `data_dir/kingscode.db`, runs migrations, and configures
    /// WAL mode with dedicated writer and reader pools.
    pub async fn open(data_dir: &Path) -> Result<Self, CoreError> {
        if let Err(err) = ensure_dir_0700(data_dir) {
            return Err(err);
        }
        let blobs_dir = data_dir.join("blobs");
        if let Err(err) = ensure_dir_0700(&blobs_dir) {
            return Err(err);
        }

        let db_path = data_dir.join(DB_FILENAME);
        let writer_opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .pragma("cache_size", SQLITE_WRITER_CACHE_SIZE_PRAGMA)
            .pragma("temp_store", SQLITE_TEMP_STORE_PRAGMA)
            .pragma("mmap_size", SQLITE_MMAP_SIZE_PRAGMA)
            .log_slow_statements(log::LevelFilter::Warn, SLOW_STATEMENT_THRESHOLD);

        let writer = match SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(WRITER_ACQUIRE_TIMEOUT)
            .connect_with(writer_opts)
            .await
        {
            Ok(pool) => pool,
            Err(err) => return Err(CoreError::Database(format!("open writer pool: {err}"))),
        };

        if let Err(err) = sqlx::migrate!("./migrations").run(&writer).await {
            return Err(CoreError::Database(format!("run migrations: {err}")));
        }

        if let Err(err) = ensure_file_0600(&db_path) {
            return Err(err);
        }

        let reader_opts = SqliteConnectOptions::new()
            .filename(&db_path)
            .read_only(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("cache_size", SQLITE_READER_CACHE_SIZE_PRAGMA)
            .pragma("temp_store", SQLITE_TEMP_STORE_PRAGMA)
            .pragma("mmap_size", SQLITE_MMAP_SIZE_PRAGMA)
            .log_slow_statements(log::LevelFilter::Warn, SLOW_STATEMENT_THRESHOLD);

        let reader = match SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(reader_opts)
            .await
        {
            Ok(pool) => pool,
            Err(err) => return Err(CoreError::Database(format!("open reader pool: {err}"))),
        };

        Ok(Self {
            writer,
            reader,
            data_dir: data_dir.to_path_buf(),
            db_path,
            blobs_dir,
        })
    }

    pub fn writer(&self) -> &SqlitePool {
        &self.writer
    }

    pub fn reader(&self) -> &SqlitePool {
        &self.reader
    }

    /// The daemon data directory this database lives in.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn blobs_dir(&self) -> &Path {
        &self.blobs_dir
    }

    /// Flushes the SQLite WAL cleanly and runs `PRAGMA optimize`.
    pub async fn checkpoint_and_optimize(&self) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&self.writer)
            .await
        {
            return Err(CoreError::Database(format!("wal_checkpoint: {err}")));
        }
        if let Err(err) = sqlx::query("PRAGMA optimize;").execute(&self.writer).await {
            return Err(CoreError::Database(format!("pragma optimize: {err}")));
        }
        Ok(())
    }

    /// Runs a non-blocking `PRAGMA wal_checkpoint(PASSIVE)` and `PRAGMA optimize` on the writer
    /// pool. Safe to call periodically while readers and writers are active.
    pub async fn passive_checkpoint_and_optimize(&self) -> Result<(), CoreError> {
        if let Err(err) = sqlx::query("PRAGMA wal_checkpoint(PASSIVE);")
            .execute(&self.writer)
            .await
        {
            return Err(CoreError::Database(format!(
                "passive wal_checkpoint: {err}"
            )));
        }
        if let Err(err) = sqlx::query("PRAGMA optimize;").execute(&self.writer).await {
            return Err(CoreError::Database(format!("pragma optimize: {err}")));
        }
        Ok(())
    }

    /// Closes both pools cleanly.
    pub async fn close(&self) {
        self.reader.close().await;
        self.writer.close().await;
    }

    /// Seeds a new desktop development instance with project data. Its identity, remote
    /// credentials and exposure settings must be independent of the installed instance.
    pub async fn seed_development_database(
        src_db: &Path,
        dest_dir: &Path,
    ) -> Result<(), CoreError> {
        if let Err(error) = ensure_dir_0700(dest_dir) {
            return Err(error);
        }
        // Keep the unfiltered copy private and outside the daemon's startup path.
        let staging = match tempfile::tempdir_in(dest_dir) {
            Ok(directory) => directory,
            Err(error) => return Err(CoreError::Io(format!("create seed directory: {error}"))),
        };
        let staged_path = staging.path().join(DB_FILENAME);
        if let Err(error) = Self::snapshot_into(src_db, &staged_path).await {
            return Err(error);
        }
        // Migrate older release databases before referencing the remote-control tables.
        let staged = match Self::open(staging.path()).await {
            Ok(database) => database,
            Err(error) => return Err(error),
        };
        let reset = sqlx::raw_sql(
            "DELETE FROM peer_link_requests; DELETE FROM peer_links; DELETE FROM auth_clients;
             DELETE FROM auth_pairing_tokens; DELETE FROM environment_meta;",
        )
        .execute(staged.writer())
        .await;
        staged.close().await;
        if let Err(error) = reset {
            return Err(CoreError::Database(format!(
                "clear remote access in development seed: {error}"
            )));
        }
        // VACUUM INTO also discards free pages that held deleted credentials.
        Self::snapshot_into(&staged_path, &dest_dir.join(DB_FILENAME)).await
    }

    /// Writes a consistent copy of the database at `src_db` to `dest_db` with `VACUUM INTO`.
    ///
    /// The source is opened read-only, so this is safe while another KingsCode instance is
    /// using it (WAL contents are included). The copy is written to a temp file and renamed into
    /// place, so `dest_db` never exists in a half-written state.
    pub async fn snapshot_into(src_db: &Path, dest_db: &Path) -> Result<(), CoreError> {
        let tmp_path = dest_db.with_extension("db.snapshot-tmp");
        let _ = fs::remove_file(&tmp_path);

        let src_opts = SqliteConnectOptions::new()
            .filename(src_db)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5));
        let mut conn = match sqlx::SqliteConnection::connect_with(&src_opts).await {
            Ok(conn) => conn,
            Err(err) => return Err(CoreError::Database(format!("open snapshot source: {err}"))),
        };
        let tmp_str = tmp_path.to_string_lossy().into_owned();
        let vacuum = sqlx::query("VACUUM INTO ?1")
            .bind(tmp_str)
            .execute(&mut conn)
            .await;
        let _ = sqlx::Connection::close(conn).await;
        if let Err(err) = vacuum {
            let _ = fs::remove_file(&tmp_path);
            return Err(CoreError::Database(format!("vacuum into snapshot: {err}")));
        }

        if let Err(err) = fs::rename(&tmp_path, dest_db) {
            let _ = fs::remove_file(&tmp_path);
            return Err(CoreError::Io(format!(
                "failed to move snapshot to {}: {err}",
                dest_db.display()
            )));
        }
        ensure_file_0600(dest_db)
    }
}
