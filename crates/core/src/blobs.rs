//! Atomic filesystem blob storage backed by SQLite metadata, thread-scoped
//! cleanup, byte-range reads, and orphaned-blob garbage collection.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::Row;
use uuid::Uuid;

use crate::CoreError;
use crate::db::{ensure_dir_0700, ensure_file_0600};
use crate::store::CoreStore;

/// Tool payloads larger than 64 KiB spill out of `thread_events.payload_json` into blobs.
pub const BLOB_SPILL_THRESHOLD_BYTES: usize = 64 * 1024;
/// Unbound upload blobs older than 24 hours are swept during startup GC.
pub const DEFAULT_UNBOUND_BLOB_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// Metadata row stored in SQLite `blobs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobRecord {
    pub id: String,
    pub thread_id: Option<String>,
    pub kind: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub storage_relpath: String,
    pub created_at_ms: i64,
}

fn now_epoch_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => match i64::try_from(dur.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

pub(crate) fn validate_blob_segment(value: &str, label: &str) -> Result<(), CoreError> {
    if value.is_empty() || value.len() > 128 {
        return Err(CoreError::InvalidInput(format!(
            "{label} must be 1..=128 characters"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(CoreError::InvalidInput(format!(
            "{label} contains disallowed characters"
        )));
    }
    Ok(())
}

fn parse_blob_relpath(relpath: &str) -> Result<(&str, &str), CoreError> {
    let mut parts = relpath.split('/');
    let Some(bucket) = parts.next() else {
        return Err(CoreError::InvalidInput(
            "invalid blob storage_relpath".to_string(),
        ));
    };
    let Some(filename) = parts.next() else {
        return Err(CoreError::InvalidInput(
            "invalid blob storage_relpath".to_string(),
        ));
    };
    if parts.next().is_some() {
        return Err(CoreError::InvalidInput(
            "invalid blob storage_relpath depth".to_string(),
        ));
    }
    if let Err(err) = validate_blob_segment(bucket, "blob bucket") {
        return Err(err);
    }
    let Some(stem) = filename.strip_suffix(".blob") else {
        return Err(CoreError::InvalidInput(
            "blob filename must end with .blob".to_string(),
        ));
    };
    if let Err(err) = validate_blob_segment(stem, "blob filename") {
        return Err(err);
    }
    Ok((bucket, filename))
}

fn write_blob_atomically(
    bucket_dir: &Path,
    final_path: &Path,
    bytes: &[u8],
) -> Result<(), CoreError> {
    if let Err(err) = ensure_dir_0700(bucket_dir) {
        return Err(err);
    }
    let tmp_path = bucket_dir.join(format!(".tmp-{}", Uuid::new_v4()));
    let mut file = match OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)
    {
        Ok(file) => file,
        Err(err) => {
            return Err(CoreError::Io(format!(
                "create temp blob {}: {err}",
                tmp_path.display()
            )));
        }
    };
    if let Err(err) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(format!(
            "write temp blob {}: {err}",
            tmp_path.display()
        )));
    }
    if let Err(err) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(format!(
            "sync temp blob {}: {err}",
            tmp_path.display()
        )));
    }
    drop(file);
    if let Err(err) = ensure_file_0600(&tmp_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(format!(
            "rename temp blob to {}: {err}",
            final_path.display()
        )));
    }
    Ok(())
}

fn commit_blob_from_file(
    bucket_dir: &Path,
    source_path: &Path,
    final_path: &Path,
) -> Result<(), CoreError> {
    if let Err(err) = ensure_dir_0700(bucket_dir) {
        return Err(err);
    }
    if let Err(err) = ensure_file_0600(source_path) {
        return Err(err);
    }
    if fs::rename(source_path, final_path).is_ok() {
        return Ok(());
    }
    if let Err(err) = fs::copy(source_path, final_path) {
        let _ = fs::remove_file(final_path);
        return Err(CoreError::Io(format!(
            "copy temp blob {} to {}: {err}",
            source_path.display(),
            final_path.display()
        )));
    }
    match OpenOptions::new().write(true).open(final_path) {
        Ok(file) => {
            if let Err(err) = file.sync_all() {
                drop(file);
                let _ = fs::remove_file(final_path);
                return Err(CoreError::Io(format!(
                    "sync copied blob {}: {err}",
                    final_path.display()
                )));
            }
        }
        Err(err) => {
            let _ = fs::remove_file(final_path);
            return Err(CoreError::Io(format!(
                "open copied blob {}: {err}",
                final_path.display()
            )));
        }
    }
    if let Err(err) = ensure_file_0600(final_path) {
        let _ = fs::remove_file(final_path);
        return Err(err);
    }
    let _ = fs::remove_file(source_path);
    Ok(())
}

struct BlobTarget {
    relpath: String,
    bucket_dir: PathBuf,
    final_path: PathBuf,
    size_bytes: i64,
}

fn read_file_slice(path: &Path, offset: u64, limit: usize) -> Result<Vec<u8>, CoreError> {
    let mut file = match OpenOptions::new().read(true).open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CoreError::NotFound(format!("blob file {}", path.display())));
        }
        Err(err) => {
            return Err(CoreError::Io(format!(
                "open blob {}: {err}",
                path.display()
            )));
        }
    };
    if offset > 0
        && let Err(err) = file.seek(SeekFrom::Start(offset))
    {
        return Err(CoreError::Io(format!(
            "seek blob {}: {err}",
            path.display()
        )));
    }
    let limit_u64 = match u64::try_from(limit) {
        Ok(n) => n,
        Err(_) => u64::MAX,
    };
    let mut limited = file.take(limit_u64);
    let mut buf = Vec::new();
    if let Err(err) = limited.read_to_end(&mut buf) {
        return Err(CoreError::Io(format!(
            "read blob {}: {err}",
            path.display()
        )));
    }
    Ok(buf)
}

fn map_blob_row(row: &sqlx::sqlite::SqliteRow) -> Result<BlobRecord, CoreError> {
    let id: String = match row.try_get("id") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob id: {err}"))),
    };
    let thread_id: Option<String> = match row.try_get("thread_id") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob thread_id: {err}"))),
    };
    let kind: String = match row.try_get("kind") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob kind: {err}"))),
    };
    let mime_type: String = match row.try_get("mime_type") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob mime_type: {err}"))),
    };
    let size_bytes: i64 = match row.try_get("size_bytes") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob size_bytes: {err}"))),
    };
    let storage_relpath: String = match row.try_get("storage_relpath") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob storage_relpath: {err}"))),
    };
    let created_at_ms: i64 = match row.try_get("created_at_ms") {
        Ok(v) => v,
        Err(err) => return Err(CoreError::Database(format!("blob created_at_ms: {err}"))),
    };
    Ok(BlobRecord {
        id,
        thread_id,
        kind,
        mime_type,
        size_bytes,
        storage_relpath,
        created_at_ms,
    })
}

impl CoreStore {
    /// Resolves a `BlobRecord`'s validated on-disk path inside `blobs_dir`.
    pub fn blob_abs_path(&self, record: &BlobRecord) -> Result<PathBuf, CoreError> {
        self.blob_relpath_to_abs(&record.storage_relpath)
    }

    pub(crate) fn blob_relpath_to_abs(&self, relpath: &str) -> Result<PathBuf, CoreError> {
        let (bucket, filename) = match parse_blob_relpath(relpath) {
            Ok(parts) => parts,
            Err(err) => return Err(err),
        };
        Ok(self.db().blobs_dir().join(bucket).join(filename))
    }

    async fn prepare_blob_target(
        &self,
        id: &str,
        thread_id: Option<&str>,
        kind: &str,
        mime_type: &str,
        size_bytes_usize: usize,
    ) -> Result<BlobTarget, CoreError> {
        if let Err(err) = validate_blob_segment(id, "blob id") {
            return Err(err);
        }
        if let Some(tid) = thread_id
            && let Err(err) = validate_blob_segment(tid, "thread id")
        {
            return Err(err);
        }
        if kind.trim().is_empty() || mime_type.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "blob kind and mime_type must not be empty".to_string(),
            ));
        }

        let existing = match sqlx::query("SELECT id FROM blobs WHERE id = ?")
            .bind(id)
            .fetch_optional(self.db().reader())
            .await
        {
            Ok(row) => row,
            Err(err) => return Err(CoreError::Database(format!("check existing blob: {err}"))),
        };
        if existing.is_some() {
            return Err(CoreError::InvalidState(format!(
                "blob '{id}' already exists"
            )));
        }

        let size_bytes = match i64::try_from(size_bytes_usize) {
            Ok(n) => n,
            Err(_) => {
                return Err(CoreError::InvalidInput(
                    "blob exceeds i64 size limit".to_string(),
                ));
            }
        };

        let bucket = match thread_id {
            Some(tid) => tid,
            None => "uploads",
        };
        let relpath = format!("{bucket}/{id}.blob");
        let bucket_dir = self.db().blobs_dir().join(bucket);
        let final_path = bucket_dir.join(format!("{id}.blob"));

        Ok(BlobTarget {
            relpath,
            bucket_dir,
            final_path,
            size_bytes,
        })
    }

    async fn insert_blob_record(
        &self,
        id: &str,
        thread_id: Option<&str>,
        kind: &str,
        mime_type: &str,
        target: BlobTarget,
    ) -> Result<BlobRecord, CoreError> {
        let now_ms = now_epoch_ms();
        let trimmed_kind = kind.trim();
        let trimmed_mime = mime_type.trim();
        if let Err(err) = sqlx::query(
            "INSERT INTO blobs (id, thread_id, kind, mime_type, size_bytes, storage_relpath, created_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(thread_id)
        .bind(trimmed_kind)
        .bind(trimmed_mime)
        .bind(target.size_bytes)
        .bind(&target.relpath)
        .bind(now_ms)
        .execute(self.db().writer())
        .await
        {
            let _ = fs::remove_file(&target.final_path);
            return Err(CoreError::Database(format!("insert blob row: {err}")));
        }

        Ok(BlobRecord {
            id: id.to_string(),
            thread_id: thread_id.map(str::to_string),
            kind: trimmed_kind.to_string(),
            mime_type: trimmed_mime.to_string(),
            size_bytes: target.size_bytes,
            storage_relpath: target.relpath,
            created_at_ms: now_ms,
        })
    }

    /// Writes `bytes` atomically under `blobs/<thread_id | uploads>/<id>.blob` and
    /// records metadata in SQLite `blobs`.
    pub async fn store_blob_with_id(
        &self,
        id: &str,
        thread_id: Option<&str>,
        kind: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<BlobRecord, CoreError> {
        let bytes_owned = bytes.to_vec();
        let target = match self
            .prepare_blob_target(id, thread_id, kind, mime_type, bytes_owned.len())
            .await
        {
            Ok(target) => target,
            Err(err) => return Err(err),
        };

        let bucket_dir = target.bucket_dir.clone();
        let final_path_write = target.final_path.clone();
        let write_join = tokio::task::spawn_blocking(move || {
            write_blob_atomically(&bucket_dir, &final_path_write, &bytes_owned)
        })
        .await;
        match write_join {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(CoreError::Io(format!("blob write task failed: {err}"))),
        }

        self.insert_blob_record(id, thread_id, kind, mime_type, target)
            .await
    }

    /// Commits a pre-written temporary file at `source_path` into
    /// `blobs/<thread_id | uploads>/<id>.blob` via atomic rename (with copy+fsync fallback)
    /// and records metadata in SQLite `blobs`.
    pub async fn store_blob_from_file(
        &self,
        id: &str,
        thread_id: Option<&str>,
        kind: &str,
        mime_type: &str,
        source_path: &Path,
        size_bytes: usize,
    ) -> Result<BlobRecord, CoreError> {
        let target = match self
            .prepare_blob_target(id, thread_id, kind, mime_type, size_bytes)
            .await
        {
            Ok(target) => target,
            Err(err) => return Err(err),
        };

        let bucket_dir = target.bucket_dir.clone();
        let final_path_commit = target.final_path.clone();
        let source_owned = source_path.to_path_buf();
        let commit_join = tokio::task::spawn_blocking(move || {
            commit_blob_from_file(&bucket_dir, &source_owned, &final_path_commit)
        })
        .await;
        match commit_join {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(CoreError::Io(format!("blob commit task failed: {err}"))),
        }

        self.insert_blob_record(id, thread_id, kind, mime_type, target)
            .await
    }

    /// Generates a new UUID v4 blob ID and persists `bytes` atomically.
    pub async fn store_blob(
        &self,
        thread_id: Option<&str>,
        kind: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<BlobRecord, CoreError> {
        let id = Uuid::new_v4().to_string();
        self.store_blob_with_id(&id, thread_id, kind, mime_type, bytes)
            .await
    }

    pub async fn get_blob(&self, blob_id: &str) -> Result<BlobRecord, CoreError> {
        if let Err(err) = validate_blob_segment(blob_id, "blob id") {
            return Err(err);
        }
        let row = match sqlx::query(
            "SELECT id, thread_id, kind, mime_type, size_bytes, storage_relpath, created_at_ms \
             FROM blobs WHERE id = ?",
        )
        .bind(blob_id)
        .fetch_optional(self.db().reader())
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return Err(CoreError::NotFound(format!("blob '{blob_id}'"))),
            Err(err) => return Err(CoreError::Database(format!("get blob: {err}"))),
        };
        map_blob_row(&row)
    }

    pub async fn read_blob_bytes(&self, blob_id: &str) -> Result<(BlobRecord, Vec<u8>), CoreError> {
        let record = match self.get_blob(blob_id).await {
            Ok(r) => r,
            Err(err) => return Err(err),
        };
        let limit = match usize::try_from(record.size_bytes.max(0)) {
            Ok(n) => n,
            Err(_) => usize::MAX,
        };
        self.read_blob_range_for_record(record, 0, limit).await
    }

    pub async fn read_blob_range(
        &self,
        blob_id: &str,
        offset: u64,
        limit: usize,
    ) -> Result<(BlobRecord, Vec<u8>), CoreError> {
        let record = match self.get_blob(blob_id).await {
            Ok(r) => r,
            Err(err) => return Err(err),
        };
        self.read_blob_range_for_record(record, offset, limit).await
    }

    async fn read_blob_range_for_record(
        &self,
        record: BlobRecord,
        offset: u64,
        limit: usize,
    ) -> Result<(BlobRecord, Vec<u8>), CoreError> {
        let abs_path = match self.blob_abs_path(&record) {
            Ok(p) => p,
            Err(err) => return Err(err),
        };
        let read_join =
            tokio::task::spawn_blocking(move || read_file_slice(&abs_path, offset, limit)).await;
        let data = match read_join {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(CoreError::Io(format!("blob read task failed: {err}"))),
        };
        Ok((record, data))
    }

    /// Associates an unbound uploaded blob with `thread_id` and moves it into
    /// `blobs/<thread_id>/<blob_id>.blob`. Idempotent when already bound to `thread_id`.
    pub async fn bind_blob_to_thread(
        &self,
        blob_id: &str,
        thread_id: &str,
    ) -> Result<BlobRecord, CoreError> {
        if let Err(err) = validate_blob_segment(blob_id, "blob id") {
            return Err(err);
        }
        if let Err(err) = validate_blob_segment(thread_id, "thread id") {
            return Err(err);
        }
        let mut record = match self.get_blob(blob_id).await {
            Ok(r) => r,
            Err(err) => return Err(err),
        };
        if let Some(ref existing_tid) = record.thread_id {
            if existing_tid == thread_id {
                return Ok(record);
            }
            return Err(CoreError::InvalidState(format!(
                "blob '{blob_id}' already bound to thread '{existing_tid}'"
            )));
        }

        let old_path = match self.blob_abs_path(&record) {
            Ok(p) => p,
            Err(err) => return Err(err),
        };
        let new_relpath = format!("{thread_id}/{blob_id}.blob");
        let new_dir = self.db().blobs_dir().join(thread_id);
        let new_path = new_dir.join(format!("{blob_id}.blob"));
        let new_path_clone = new_path.clone();
        let old_path_clone = old_path.clone();
        let move_join = tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            if let Err(err) = ensure_dir_0700(&new_dir) {
                return Err(err);
            }
            if old_path_clone != new_path_clone
                && let Err(err) = fs::rename(&old_path_clone, &new_path_clone)
            {
                return Err(CoreError::Io(format!(
                    "move blob {} -> {}: {err}",
                    old_path_clone.display(),
                    new_path_clone.display()
                )));
            }
            Ok(())
        })
        .await;
        match move_join {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(err) => return Err(CoreError::Io(format!("blob bind move failed: {err}"))),
        }

        let res = match sqlx::query(
            "UPDATE blobs SET thread_id = ?, storage_relpath = ? WHERE id = ? AND thread_id IS NULL",
        )
        .bind(thread_id)
        .bind(&new_relpath)
        .bind(blob_id)
        .execute(self.db().writer())
        .await
        {
            Ok(r) => r,
            Err(err) => {
                let _ = fs::rename(&new_path, &old_path);
                return Err(CoreError::Database(format!("bind blob row: {err}")));
            }
        };
        if res.rows_affected() == 0 {
            let _ = fs::rename(&new_path, &old_path);
            return Err(CoreError::InvalidState(format!(
                "blob '{blob_id}' state changed while binding"
            )));
        }

        record.thread_id = Some(thread_id.to_string());
        record.storage_relpath = new_relpath;
        Ok(record)
    }

    /// Deletes a pending upload's SQLite metadata row and on-disk file. Blobs already bound to
    /// a thread are kept and reported as not deleted: clients release their composer uploads
    /// after sending, and by then the sent message owns the file.
    pub async fn delete_unbound_blob(&self, blob_id: &str) -> Result<bool, CoreError> {
        if let Err(err) = validate_blob_segment(blob_id, "blob id") {
            return Err(err);
        }
        let existing = match self.get_blob(blob_id).await {
            Ok(rec) => Some(rec),
            Err(CoreError::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let Some(record) = existing else {
            return Ok(false);
        };
        let abs_path = self.blob_abs_path(&record).ok();

        let res = match sqlx::query("DELETE FROM blobs WHERE id = ? AND thread_id IS NULL")
            .bind(blob_id)
            .execute(self.db().writer())
            .await
        {
            Ok(r) => r,
            Err(err) => return Err(CoreError::Database(format!("delete blob row: {err}"))),
        };
        let deleted = res.rows_affected() > 0;
        if deleted && let Some(path) = abs_path {
            let _ = fs::remove_file(path);
        }
        Ok(deleted)
    }

    /// Deletes all `blobs` rows bound to `thread_id` (inside SQLite transactionally if
    /// part of caller's tx or standalone) and unlinks all files under `<blobs_dir>/<thread_id>`.
    pub(crate) async fn collect_and_delete_thread_blob_rows(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        thread_id: &str,
    ) -> Result<Vec<PathBuf>, CoreError> {
        let rows = match sqlx::query("SELECT storage_relpath FROM blobs WHERE thread_id = ?")
            .bind(thread_id)
            .fetch_all(&mut **tx)
            .await
        {
            Ok(r) => r,
            Err(err) => return Err(CoreError::Database(format!("list thread blobs: {err}"))),
        };
        let mut paths = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(rel) = row.try_get::<String, _>("storage_relpath")
                && let Ok(abs) = self.blob_relpath_to_abs(&rel)
            {
                paths.push(abs);
            }
        }
        if let Err(err) = sqlx::query("DELETE FROM blobs WHERE thread_id = ?")
            .bind(thread_id)
            .execute(&mut **tx)
            .await
        {
            return Err(CoreError::Database(format!(
                "delete thread blob rows: {err}"
            )));
        }
        Ok(paths)
    }

    pub(crate) fn unlink_thread_blob_files(&self, thread_id: &str, paths: Vec<PathBuf>) {
        for path in paths {
            let _ = fs::remove_file(path);
        }
        self.remove_thread_blobs(thread_id);
    }

    /// Removes expired unbound upload blobs, lingering `.tmp-*` write files, and
    /// unreferenced `.blob` files whose `storage_relpath` no longer exists in SQLite.
    pub async fn gc_orphaned_blobs(
        &self,
        now_ms: i64,
        max_unbound_age_ms: i64,
        remove_all_temps: bool,
    ) -> Result<usize, CoreError> {
        let cutoff = now_ms.saturating_sub(max_unbound_age_ms);
        let expired_rows = match sqlx::query(
            "SELECT storage_relpath FROM blobs WHERE thread_id IS NULL AND created_at_ms < ?",
        )
        .bind(cutoff)
        .fetch_all(self.db().reader())
        .await
        {
            Ok(r) => r,
            Err(err) => return Err(CoreError::Database(format!("select expired blobs: {err}"))),
        };

        let mut removed_count: usize = 0;
        if !expired_rows.is_empty() {
            let res = match sqlx::query(
                "DELETE FROM blobs WHERE thread_id IS NULL AND created_at_ms < ?",
            )
            .bind(cutoff)
            .execute(self.db().writer())
            .await
            {
                Ok(r) => r,
                Err(err) => {
                    return Err(CoreError::Database(format!("delete expired blobs: {err}")));
                }
            };
            if let Ok(n) = usize::try_from(res.rows_affected()) {
                removed_count += n;
            }
            for row in expired_rows {
                if let Ok(rel) = row.try_get::<String, _>("storage_relpath")
                    && let Ok(abs) = self.blob_relpath_to_abs(&rel)
                {
                    let _ = fs::remove_file(abs);
                }
            }
        }

        let live_rows = match sqlx::query("SELECT storage_relpath FROM blobs")
            .fetch_all(self.db().reader())
            .await
        {
            Ok(r) => r,
            Err(err) => return Err(CoreError::Database(format!("list live blobs: {err}"))),
        };
        let mut known_relpaths = HashSet::with_capacity(live_rows.len());
        for row in live_rows {
            if let Ok(rel) = row.try_get::<String, _>("storage_relpath") {
                known_relpaths.insert(rel);
            }
        }

        let blobs_dir = self.db().blobs_dir().to_path_buf();
        let disk_sweep = tokio::task::spawn_blocking(move || {
            let mut swept: usize = 0;
            let Ok(bucket_entries) = fs::read_dir(&blobs_dir) else {
                return swept;
            };
            for bucket_entry in bucket_entries.flatten() {
                let bucket_path = bucket_entry.path();
                if !bucket_path.is_dir() {
                    if let Some(name) = bucket_path.file_name().and_then(|n| n.to_str())
                        && (!name.starts_with(".tmp-") || remove_all_temps)
                        && fs::remove_file(&bucket_path).is_ok()
                    {
                        swept += 1;
                    }
                    continue;
                }
                let Some(bucket_name) = bucket_path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Ok(file_entries) = fs::read_dir(&bucket_path) else {
                    continue;
                };
                let mut remaining_files = 0usize;
                for file_entry in file_entries.flatten() {
                    let file_path = file_entry.path();
                    let Some(file_name) = file_path.file_name().and_then(|n| n.to_str()) else {
                        remaining_files += 1;
                        continue;
                    };
                    if file_name.starts_with(".tmp-") && remove_all_temps {
                        if fs::remove_file(&file_path).is_ok() {
                            swept += 1;
                        }
                        continue;
                    }
                    let relpath = format!("{bucket_name}/{file_name}");
                    if !known_relpaths.contains(&relpath) {
                        if file_path.is_file() && fs::remove_file(&file_path).is_ok() {
                            swept += 1;
                        } else {
                            remaining_files += 1;
                        }
                    } else {
                        remaining_files += 1;
                    }
                }
                if remaining_files == 0 && bucket_name != "uploads" {
                    let _ = fs::remove_dir(&bucket_path);
                }
            }
            swept
        })
        .await;

        if let Ok(swept) = disk_sweep {
            removed_count += swept;
        }
        Ok(removed_count)
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Display;
    use std::fs;

    use crate::{CoreDb, CoreError, CoreStore};

    use super::{DEFAULT_UNBOUND_BLOB_MAX_AGE_MS, now_epoch_ms};

    fn ok_or_panic<T, E: Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(err) => panic!("{context}: {err}"),
        }
    }

    #[tokio::test]
    async fn store_blob_from_file_commits_temp_file_and_reads_bytes() {
        let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
        let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
        let store = CoreStore::new(db);

        let payload = b"streamed blob content from temp file";
        let source_path = store.db().blobs_dir().join(".tmp-upload-test-commit");
        ok_or_panic(fs::write(&source_path, payload), "write temp upload");

        let record = ok_or_panic(
            store
                .store_blob_from_file(
                    "blob-from-file-1",
                    None,
                    "attachment",
                    "text/plain",
                    &source_path,
                    payload.len(),
                )
                .await,
            "store_blob_from_file",
        );

        assert!(!source_path.exists(), "source temp file must be moved");
        let expected_size = match i64::try_from(payload.len()) {
            Ok(n) => n,
            Err(err) => panic!("payload len conversion failed: {err}"),
        };
        assert_eq!(record.size_bytes, expected_size);

        let (read_record, read_bytes) = ok_or_panic(
            store.read_blob_bytes("blob-from-file-1").await,
            "read_blob_bytes",
        );
        assert_eq!(read_record.id, "blob-from-file-1");
        assert_eq!(read_record.size_bytes, expected_size);
        assert_eq!(read_bytes, payload);
    }

    #[tokio::test]
    async fn store_blob_from_file_rejects_duplicate_id_without_deleting_existing_blob() {
        let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
        let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
        let store = CoreStore::new(db);

        let original_payload = b"original blob payload";
        let existing = ok_or_panic(
            store
                .store_blob_with_id(
                    "dup-blob-1",
                    None,
                    "attachment",
                    "application/octet-stream",
                    original_payload,
                )
                .await,
            "store original blob",
        );
        let existing_abs = ok_or_panic(store.blob_abs_path(&existing), "existing blob path");
        assert!(existing_abs.exists(), "existing blob file must exist");

        let new_payload = b"replacement payload";
        let source_path = store.db().blobs_dir().join(".tmp-upload-dup-test");
        ok_or_panic(fs::write(&source_path, new_payload), "write temp upload");

        let err = match store
            .store_blob_from_file(
                "dup-blob-1",
                None,
                "attachment",
                "application/octet-stream",
                &source_path,
                new_payload.len(),
            )
            .await
        {
            Ok(rec) => panic!("expected duplicate ID error, got {rec:?}"),
            Err(err) => err,
        };
        assert!(
            matches!(err, CoreError::InvalidState(_)),
            "expected InvalidState for duplicate ID, got {err:?}"
        );
        assert!(
            existing_abs.exists(),
            "existing blob file must remain untouched"
        );
        let (_, stored_bytes) = ok_or_panic(
            store.read_blob_bytes("dup-blob-1").await,
            "read existing blob",
        );
        assert_eq!(stored_bytes, original_payload);
    }

    #[tokio::test]
    async fn gc_orphaned_blobs_preserves_top_level_temp_upload_unless_remove_all_temps() {
        let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
        let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
        let store = CoreStore::new(db);

        let temp_upload = store.db().blobs_dir().join(".tmp-upload-live-123");
        let stray_file = store.db().blobs_dir().join("stray-top-level.bin");
        ok_or_panic(fs::write(&temp_upload, b"in-flight"), "write temp upload");
        ok_or_panic(fs::write(&stray_file, b"stray"), "write stray file");

        let swept_without_temps = ok_or_panic(
            store
                .gc_orphaned_blobs(now_epoch_ms(), DEFAULT_UNBOUND_BLOB_MAX_AGE_MS, false)
                .await,
            "gc with remove_all_temps=false",
        );
        assert_eq!(swept_without_temps, 1);
        assert!(
            temp_upload.exists(),
            "top-level .tmp-upload-* must be preserved when remove_all_temps=false"
        );
        assert!(
            !stray_file.exists(),
            "non-temp stray top-level file must be swept when remove_all_temps=false"
        );

        let swept_with_temps = ok_or_panic(
            store
                .gc_orphaned_blobs(now_epoch_ms(), DEFAULT_UNBOUND_BLOB_MAX_AGE_MS, true)
                .await,
            "gc with remove_all_temps=true",
        );
        assert_eq!(swept_with_temps, 1);
        assert!(
            !temp_upload.exists(),
            "top-level .tmp-upload-* must be swept when remove_all_temps=true"
        );
    }
}
