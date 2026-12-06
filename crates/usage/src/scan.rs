//! Finds transcript files, reads their usage records, and keeps a per-file cache on disk so
//! unchanged files are not parsed again and usage from deleted transcripts is kept.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use kingscode_protocol::UsageProviderKind;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::antigravity;
use crate::claude;
use crate::codex::{self, CodexScanState, contains};
use crate::opencode::{self, OpenCodeDbCursor};
use crate::records::{RollupBuilder, UsageRecord, UsageRollup, rollup_malformed_timestamps};
use crate::subq;

/// Bump when parsing or cache representation changes, so older caches are migrated or rebuilt.
const SCAN_CACHE_VERSION: u32 = 2;
const LEGACY_SCAN_CACHE_VERSION: u32 = 1;
pub(crate) const SCAN_CACHE_FILE_NAME: &str = "usage-scan-cache.json";

pub(crate) struct TranscriptFile {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) mtime_ms: f64,
}

pub(crate) struct TranscriptListing {
    pub(crate) files: Vec<TranscriptFile>,
    /// Directories or files that could not be read.
    pub(crate) failed_paths: u64,
}

fn modified_ms(metadata: &fs::Metadata) -> Option<f64> {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => Some(elapsed.as_secs_f64() * 1000.0),
            Err(_) => None,
        },
        Err(_) => None,
    }
}

/// Every `.jsonl` file under `root` modified at or after `since_ms`, sorted by path so the
/// first copy of a duplicated record is always the same one. Symlinked directories are not followed, so a link cycle cannot loop.
pub(crate) fn list_transcript_files(root: &Path, since_ms: f64) -> TranscriptListing {
    list_files_matching(root, since_ms, |path| {
        path.extension().and_then(|extension| extension.to_str()) == Some("jsonl")
    })
}

/// Lists transcript files for `provider` under `root` modified at or after `since_ms`.
pub(crate) fn list_files_for_provider(
    root: &Path,
    provider: UsageProviderKind,
    since_ms: f64,
) -> TranscriptListing {
    match provider {
        UsageProviderKind::Claude | UsageProviderKind::Codex => {
            list_transcript_files(root, since_ms)
        }
        UsageProviderKind::OpenCode => {
            let messages_dir = root.join("storage").join("message");
            if !messages_dir.is_dir() {
                return TranscriptListing {
                    files: Vec::new(),
                    failed_paths: 0,
                };
            }
            list_files_matching(&messages_dir, since_ms, |path| {
                path.extension().and_then(|extension| extension.to_str()) == Some("json")
            })
        }
        UsageProviderKind::Antigravity => list_files_matching(root, since_ms, |path| {
            path.file_name().and_then(|name| name.to_str()) == Some("transcript.jsonl")
        }),
        UsageProviderKind::Subq => list_files_matching(root, since_ms, |path| {
            path.extension().and_then(|extension| extension.to_str()) == Some("jsonl")
        }),
    }
}

fn list_files_matching<F>(root: &Path, since_ms: f64, matches_file: F) -> TranscriptListing
where
    F: Fn(&Path) -> bool,
{
    let mut listing = TranscriptListing {
        files: Vec::new(),
        failed_paths: 0,
    };
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                listing.failed_paths += 1;
                continue;
            }
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                listing.failed_paths += 1;
                continue;
            };
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !matches_file(&path) {
                continue;
            }
            match fs::metadata(&path) {
                Ok(metadata) => {
                    let Some(mtime_ms) = modified_ms(&metadata) else {
                        continue;
                    };
                    if mtime_ms >= since_ms {
                        listing.files.push(TranscriptFile {
                            path,
                            size: metadata.len(),
                            mtime_ms,
                        });
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => listing.failed_paths += 1,
            }
        }
    }
    listing.files.sort_by(|a, b| a.path.cmp(&b.path));
    listing
}

/// `device:inode` of a directory, which tells apart machines sharing a hostname and path.
pub(crate) fn directory_volume_id(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match fs::metadata(path) {
            Ok(metadata) => format!("{}:{}", metadata.dev(), metadata.ino()),
            Err(_) => String::new(),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        String::new()
    }
}

/// Pre-aggregated usage rollups of one transcript (or `opencode.db`), as of the size and
/// modification time it was read at.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedFile {
    pub(crate) provider: UsageProviderKind,
    pub(crate) size: u64,
    #[serde(rename = "mtimeMs")]
    pub(crate) mtime_ms: f64,
    #[serde(default)]
    pub(crate) rollups: Vec<UsageRollup>,
    /// Counts of malformed records grouped by 15-minute UTC slot `(quarter_hour_slot, count)`.
    #[serde(
        default,
        rename = "malformedSlots",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) malformed_slots: Vec<(i64, u64)>,
    /// Incremental SQLite keyset cursor when this entry represents `opencode.db`.
    #[serde(
        default,
        rename = "opencodeCursor",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) opencode_cursor: Option<OpenCodeDbCursor>,
    /// True when the previous incremental scan observed unfinalized (`pending`) rows in
    /// `opencode.db`, so unchanged `(size, mtime_ms)` must re-query SQLite instead of hitting cache.
    #[serde(
        default,
        rename = "opencodeHasPending",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub(crate) opencode_has_pending: bool,
}

impl CachedFile {
    /// Builds a compact rollup cache entry from raw parsed records and malformed timestamps.
    pub(crate) fn from_raw_records(
        provider: UsageProviderKind,
        size: u64,
        mtime_ms: f64,
        records: Vec<UsageRecord>,
        malformed: Vec<i64>,
    ) -> Self {
        let mut builder = RollupBuilder::default();
        for record in records {
            builder.add_record(record);
        }
        Self {
            provider,
            size,
            mtime_ms,
            rollups: builder.finish(),
            malformed_slots: rollup_malformed_timestamps(&malformed),
            opencode_cursor: None,
            opencode_has_pending: false,
        }
    }
}

#[derive(Deserialize)]
struct ScanCacheHeader {
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct ScanCacheDocument {
    version: u32,
    files: HashMap<PathBuf, CachedFile>,
}

/// Legacy v1 cache entry kept for seamless in-place migration to v2 rollups on load.
#[derive(Deserialize)]
struct CachedFileV1 {
    provider: UsageProviderKind,
    size: u64,
    #[serde(rename = "mtimeMs")]
    mtime_ms: f64,
    records: Vec<UsageRecord>,
    #[serde(default)]
    malformed: Vec<i64>,
}

#[derive(Deserialize)]
struct ScanCacheDocumentV1 {
    files: HashMap<PathBuf, CachedFileV1>,
}

/// Reads the saved cache, migrating v1 raw-record caches into compact v2 rollups on load.
/// Returns `(files, migrated)`. Missing, unreadable, or unknown-version files safely start empty.
pub(crate) fn load_scan_cache(data_dir: &Path) -> (HashMap<PathBuf, CachedFile>, bool) {
    let path = data_dir.join(SCAN_CACHE_FILE_NAME);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => return (HashMap::new(), false),
    };
    let version = match serde_json::from_slice::<ScanCacheHeader>(&bytes) {
        Ok(header) => header.version,
        Err(error) => {
            warn!(%error, "ignoring unreadable usage scan cache");
            return (HashMap::new(), false);
        }
    };
    if version == SCAN_CACHE_VERSION {
        match serde_json::from_slice::<ScanCacheDocument>(&bytes) {
            Ok(document) => (document.files, false),
            Err(error) => {
                warn!(%error, "ignoring unreadable v2 usage scan cache");
                (HashMap::new(), false)
            }
        }
    } else if version == LEGACY_SCAN_CACHE_VERSION {
        match serde_json::from_slice::<ScanCacheDocumentV1>(&bytes) {
            Ok(document) => {
                let mut migrated = HashMap::with_capacity(document.files.len());
                for (file_path, entry) in document.files {
                    // Skip legacy v1 opencode.db entry so the first v2 scan seeds the SQLite
                    // incremental cursor cleanly from the database.
                    let is_opencode_db = entry.provider == UsageProviderKind::OpenCode
                        && file_path.file_name().and_then(|name| name.to_str())
                            == Some("opencode.db");
                    if is_opencode_db {
                        continue;
                    }
                    migrated.insert(
                        file_path,
                        CachedFile::from_raw_records(
                            entry.provider,
                            entry.size,
                            entry.mtime_ms,
                            entry.records,
                            entry.malformed,
                        ),
                    );
                }
                (migrated, true)
            }
            Err(error) => {
                warn!(%error, "ignoring unreadable legacy v1 usage scan cache");
                (HashMap::new(), false)
            }
        }
    } else {
        (HashMap::new(), false)
    }
}

/// Writes `contents` to `path` through a temporary file, so a crash never leaves half a file.
pub(crate) fn write_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    match fs::write(&temporary, contents) {
        Ok(()) => {}
        Err(error) => return Err(error),
    }
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

pub(crate) fn save_scan_cache(data_dir: &Path, files: &HashMap<PathBuf, CachedFile>) {
    #[derive(Serialize)]
    struct Borrowed<'a> {
        version: u32,
        files: &'a HashMap<PathBuf, CachedFile>,
    }
    let document = Borrowed {
        version: SCAN_CACHE_VERSION,
        files,
    };
    let bytes = match serde_json::to_vec(&document) {
        Ok(bytes) => bytes,
        Err(error) => {
            warn!(%error, "could not encode the usage scan cache");
            return;
        }
    };
    if let Err(error) = write_atomically(&data_dir.join(SCAN_CACHE_FILE_NAME), &bytes) {
        warn!(%error, "could not save the usage scan cache");
    }
}

/// All usage records and malformed-record timestamps in one transcript; `None` when it
/// cannot be read, which callers must not cache as empty.
pub(crate) fn read_transcript(
    path: &Path,
    provider: UsageProviderKind,
) -> Option<(Vec<UsageRecord>, Vec<i64>)> {
    if provider == UsageProviderKind::OpenCode {
        return opencode::read_message_json(path);
    }
    let Ok(file) = File::open(path) else {
        return None;
    };
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line: Vec<u8> = Vec::new();
    let mut records: Vec<UsageRecord> = Vec::new();
    let mut codex_state = CodexScanState::default();
    let antigravity_session_id = if provider == UsageProviderKind::Antigravity {
        antigravity::session_id_from_path(path)
    } else {
        String::new()
    };
    let subq_session_id = if provider == UsageProviderKind::Subq {
        subq::session_id_from_path(path)
    } else {
        String::new()
    };
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return None,
        }
        match provider {
            UsageProviderKind::Claude => {
                if contains(&line, claude::USAGE_MARKER) {
                    records.extend(claude::parse_line(&line));
                }
            }
            UsageProviderKind::Codex => {
                if codex::USAGE_MARKERS
                    .iter()
                    .any(|marker| contains(&line, marker))
                {
                    records.extend(codex::parse_line(&line, &mut codex_state));
                }
            }
            UsageProviderKind::Antigravity => {
                if contains(&line, antigravity::USAGE_MARKER) {
                    records.extend(antigravity::parse_line(&line, &antigravity_session_id));
                }
            }
            UsageProviderKind::Subq => {
                if contains(&line, subq::USAGE_MARKER) {
                    records.extend(subq::parse_line(&line, &subq_session_id));
                }
            }
            UsageProviderKind::OpenCode => {}
        }
    }
    Some((records, codex_state.malformed_timestamps))
}
