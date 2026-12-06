//! Usage tracking for the Usage page: scans Claude Code, Codex, OpenCode, and Antigravity
//! CLI transcripts on this machine, prices each model call with LiteLLM's published rates (or the
//! user's overrides), and buckets tokens and cost by day or hour. Also reads the account limits
//! Codex last reported and asks OpenCode Go for its own.

mod aggregate;
mod antigravity;
mod claude;
mod codex;
mod opencode;
mod opencode_limits;
mod pricing;
mod records;
mod scan;
mod subq;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kingscode_protocol::{
    USAGE_CONTRACT_VERSION, UsagePricing, UsagePricingStatus, UsageProviderKind, UsageResolution,
    UsageSource, UsageSourceFingerprint, UsageSourceStatus, UsageSummary, UsageSummaryParams,
};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::Mutex;
use tracing::warn;

use crate::aggregate::{AggregatorOptions, DayFormatter, UsageAggregator};
use crate::pricing::{RateTable, is_unlisted_model, override_rates, parse_rate_table};
use crate::records::{
    ROLLUP_SLOT_MS, RollupBuilder, UsageRecord, UsageRollup, merge_malformed_slots,
    quarter_hour_slot, slot_start_ms,
};
use crate::scan::{
    CachedFile, directory_volume_id, list_files_for_provider, load_scan_cache, read_transcript,
    save_scan_cache, write_atomically,
};

pub use crate::codex::read_codex_usage_limits;
pub use crate::opencode_limits::read_opencode_go_usage_limits;

const LITELLM_RATES_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
/// GitHub's API serves the same file when raw.githubusercontent.com is blocked.
const LITELLM_RATES_API_URL: &str = "https://api.github.com/repos/BerriAI/litellm/contents/model_prices_and_context_window.json?ref=main";
const RATES_CACHE_FILE_NAME: &str = "usage-model-rates.json";
const HOST_ID_FILE_NAME: &str = "usage-host-id";
const RATES_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Forced refreshes and retries after a failure wait at least this long.
const RATES_REFRESH_FLOOR_MS: i64 = 60_000;
const RATES_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Transcripts are filtered by modification time; records can be older than the file's mtime
/// allows only by clock skew and late writes, so files this much older than the window count.
const MTIME_SLACK_MS: i64 = 36 * 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_HOURLY_WINDOW_MS: i64 = DAY_MS;

#[derive(Debug, Error)]
pub enum UsageError {
    #[error("{0}")]
    InvalidWindow(String),
    #[error("{0}")]
    ScanFailed(String),
}

/// Where each provider's local usage is read from, resolved from the agent environment.
pub struct UsageDirectories {
    pub claude_projects: PathBuf,
    pub codex_sessions: PathBuf,
    pub opencode_data: PathBuf,
    pub antigravity_brain: PathBuf,
    /// The SubQ session actor's usage ledger, under the daemon's data directory; `None` when
    /// the caller has no data directory (such as Codex-only limit readers).
    pub subq_usage: Option<PathBuf>,
}

impl UsageDirectories {
    /// Honors `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, and `XDG_DATA_HOME`, defaulting under `HOME`.
    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        let home = match env
            .get("HOME")
            .or_else(|| env.get("USERPROFILE"))
            .filter(|home| !home.trim().is_empty())
        {
            Some(home) => PathBuf::from(home),
            None => match std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
                Some(home) => PathBuf::from(home),
                None => PathBuf::from("."),
            },
        };
        let configured = |key: &str, fallback: &str| -> PathBuf {
            match env.get(key).map(|value| value.trim()) {
                Some(value) if !value.is_empty() => PathBuf::from(value),
                _ => home.join(fallback),
            }
        };
        Self {
            claude_projects: configured("CLAUDE_CONFIG_DIR", ".claude").join("projects"),
            codex_sessions: configured("CODEX_HOME", ".codex").join("sessions"),
            opencode_data: configured("XDG_DATA_HOME", ".local/share").join("opencode"),
            antigravity_brain: home.join(".gemini").join("antigravity-cli").join("brain"),
            subq_usage: None,
        }
    }

    /// Adds the SubQ usage ledger under the daemon's data directory.
    pub fn with_subq_usage(mut self, data_dir: &Path) -> Self {
        self.subq_usage = Some(data_dir.join("subq-usage"));
        self
    }
}

struct RateState {
    table: Arc<RateTable>,
    fetched_at_ms: Option<i64>,
    last_failed_at_ms: Option<i64>,
    status: UsagePricingStatus,
    loaded_saved: bool,
    /// Models a forced refresh already looked for, so each triggers at most one.
    checked_unlisted: HashSet<String>,
}

/// Pre-aggregated rollups of one transcript that fall inside the requested window.
struct FileRollups {
    /// Original file path when the file still exists on disk; re-read if another file in the
    /// same provider shares a session ID or if a rollup straddles an unaligned hourly boundary.
    live_path: Option<PathBuf>,
    rollups: Vec<UsageRollup>,
    malformed: u64,
    /// Exact in-window records read from `opencode.db` when an unaligned hourly window straddles
    /// one or more rollup boundaries.
    exact_records: Option<Vec<UsageRecord>>,
    /// True when at least one rollup or malformed slot overlaps an unaligned hourly boundary.
    straddles_hourly_boundary: bool,
    /// True when this out-of-window live file is included solely to seed cross-file deduplication
    /// keys for a shared Claude/Codex session.
    force_raw_dedup: bool,
}

struct DirectoryScan {
    provider: UsageProviderKind,
    dir: String,
    volume_id: String,
    exists: bool,
    files: Vec<FileRollups>,
    shared_sessions: HashSet<String>,
    unread: u64,
}

/// Scans transcripts and prices usage. Scans run one at a time; parsed files are cached in
/// memory and in `data_dir`.
pub struct UsageService {
    data_dir: PathBuf,
    files: Mutex<Option<HashMap<PathBuf, CachedFile>>>,
    rates: Mutex<RateState>,
    http: Mutex<Option<reqwest::Client>>,
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn iso_from_ms(timestamp_ms: i64) -> Option<String> {
    match jiff::Timestamp::from_millisecond(timestamp_ms) {
        Ok(timestamp) => Some(timestamp.to_string()),
        Err(_) => None,
    }
}

fn parse_day_start_ms(day: &str) -> Option<i64> {
    match day.parse::<jiff::civil::Date>() {
        Ok(date) => match date.to_zoned(jiff::tz::TimeZone::UTC) {
            Ok(zoned) => Some(zoned.timestamp().as_millisecond()),
            Err(_) => None,
        },
        Err(_) => None,
    }
}

fn parse_instant_ms(text: Option<&str>) -> Option<i64> {
    match text.map(str::parse::<jiff::Timestamp>) {
        Some(Ok(timestamp)) => Some(timestamp.as_millisecond()),
        _ => None,
    }
}

/// The JSON key of a Codex event that also appears in another rollout of the same session.
fn shared_event_key(record: &UsageRecord) -> String {
    json!([
        record.provider.as_str(),
        record.session_id,
        record.timestamp_ms,
        record.model,
        [
            record.totals.uncached_input_tokens,
            record.totals.cached_input_tokens,
            record.totals.cache_creation_tokens,
            record.totals.output_tokens,
            record.totals.reasoning_tokens
        ]
    ])
    .to_string()
}

fn canonical_model_name<'a>(
    model: &'a str,
    aliases: impl FnOnce(&str) -> Option<&'a str>,
) -> &'a str {
    match aliases(model) {
        Some(alias) => alias,
        None => model,
    }
}

fn slot_overlaps_hourly_window(slot: i64, since_ms: i64, until_ms: i64) -> bool {
    let start = slot_start_ms(slot);
    start.saturating_add(ROLLUP_SLOT_MS) > since_ms && start < until_ms
}

fn slot_straddles_hourly_boundary(slot: i64, since_ms: i64, until_ms: i64) -> bool {
    let start = slot_start_ms(slot);
    let end = start.saturating_add(ROLLUP_SLOT_MS);
    (start < since_ms && end > since_ms) || (start < until_ms && end > until_ms)
}

fn is_aligned_hourly_window(hourly_window: Option<(i64, i64)>) -> bool {
    match hourly_window {
        None => true,
        Some((since_ms, until_ms)) => {
            since_ms.rem_euclid(ROLLUP_SLOT_MS) == 0 && until_ms.rem_euclid(ROLLUP_SLOT_MS) == 0
        }
    }
}

fn slot_in_window(
    slot: i64,
    hourly_window: Option<(i64, i64)>,
    days: &mut DayFormatter,
    since_day: &str,
    until_day: &str,
) -> bool {
    match hourly_window {
        Some((since_ms, until_ms)) => slot_overlaps_hourly_window(slot, since_ms, until_ms),
        None => {
            let day = days.day(slot_start_ms(slot));
            day.as_str() >= since_day && day.as_str() <= until_day
        }
    }
}

/// Session IDs appearing in more than one file (live or retained) within a Claude or Codex
/// directory scan (resumed or forked transcripts that may duplicate billed calls across files).
fn shared_sessions_for_directory(
    provider: UsageProviderKind,
    cache: &HashMap<PathBuf, CachedFile>,
    file_paths: &[PathBuf],
) -> HashSet<String> {
    if !matches!(
        provider,
        UsageProviderKind::Claude | UsageProviderKind::Codex
    ) {
        return HashSet::new();
    }
    let mut seen_once: HashSet<String> = HashSet::new();
    let mut shared: HashSet<String> = HashSet::new();
    for path in file_paths {
        let Some(cached) = cache.get(path) else {
            continue;
        };
        if cached.provider != provider {
            continue;
        }
        let mut file_sessions: HashSet<&str> = HashSet::new();
        for rollup in &cached.rollups {
            for session_id in &rollup.session_ids {
                if !session_id.is_empty() {
                    file_sessions.insert(session_id.as_str());
                }
            }
        }
        for session_id in file_sessions {
            if !seen_once.insert(session_id.to_string()) {
                shared.insert(session_id.to_string());
            }
        }
    }
    shared
}

struct PendingOpenCodeDb {
    scan_index: usize,
    db_path: PathBuf,
    size: u64,
    mtime_ms: f64,
    cache_hit: bool,
}

#[allow(clippy::too_many_arguments)]
fn filter_rollups_for_window(
    live_path: Option<PathBuf>,
    rollups: &[UsageRollup],
    malformed_slots: &[(i64, u64)],
    hourly_window: Option<(i64, i64)>,
    days: &mut DayFormatter,
    since_day: &str,
    until_day: &str,
) -> Option<FileRollups> {
    let unaligned_bounds = if is_aligned_hourly_window(hourly_window) {
        None
    } else {
        hourly_window
    };
    let mut matching_rollups = Vec::new();
    let mut straddles = false;
    for rollup in rollups {
        if slot_in_window(
            rollup.quarter_hour_slot,
            hourly_window,
            days,
            since_day,
            until_day,
        ) {
            if let Some((since_ms, until_ms)) = unaligned_bounds
                && slot_straddles_hourly_boundary(rollup.quarter_hour_slot, since_ms, until_ms)
            {
                straddles = true;
            }
            matching_rollups.push(rollup.clone());
        }
    }
    let mut malformed = 0u64;
    for &(slot, count) in malformed_slots {
        if slot_in_window(slot, hourly_window, days, since_day, until_day) {
            if count > 0
                && let Some((since_ms, until_ms)) = unaligned_bounds
                && slot_straddles_hourly_boundary(slot, since_ms, until_ms)
            {
                straddles = true;
            }
            malformed = malformed.saturating_add(count);
        }
    }
    if matching_rollups.is_empty() && malformed == 0 {
        None
    } else {
        Some(FileRollups {
            live_path,
            rollups: matching_rollups,
            malformed,
            exact_records: None,
            straddles_hourly_boundary: straddles,
            force_raw_dedup: false,
        })
    }
}

/// Scans every directory, reusing cached compact rollups whose size and mtime are unchanged and
/// keeping cached entries that no longer exist when they are newer than `retained_since_ms`.
#[allow(clippy::too_many_arguments)]
fn scan_directories(
    cache: &mut HashMap<PathBuf, CachedFile>,
    directories: &[(UsageProviderKind, PathBuf)],
    window_start_ms: i64,
    retained_since_ms: i64,
    hourly_window: Option<(i64, i64)>,
    days: &mut DayFormatter,
    since_day: &str,
    until_day: &str,
) -> (Vec<DirectoryScan>, bool, Option<PendingOpenCodeDb>) {
    let mut dirty = false;
    let mut scans = Vec::new();
    let mut pending_opencode_db = None;
    for (provider, directory) in directories {
        let provider = *provider;
        let dir = match std::fs::canonicalize(directory) {
            Ok(resolved) => resolved,
            Err(_) => directory.clone(),
        };
        let mut scan = DirectoryScan {
            provider,
            dir: dir.to_string_lossy().into_owned(),
            volume_id: directory_volume_id(&dir),
            exists: dir.is_dir(),
            files: Vec::new(),
            shared_sessions: HashSet::new(),
            unread: 0,
        };
        let mut live: HashSet<PathBuf> = HashSet::new();
        let mut live_entries: Vec<(PathBuf, bool, Option<FileRollups>)> = Vec::new();
        if scan.exists {
            let listing = list_files_for_provider(&dir, provider, window_start_ms as f64);
            scan.unread += listing.failed_paths;
            for file in listing.files {
                live.insert(file.path.clone());
                let cache_hit = cache
                    .get(&file.path)
                    .filter(|cached| {
                        cached.provider == provider
                            && cached.size == file.size
                            && cached.mtime_ms == file.mtime_ms
                    })
                    .is_some();
                if cache_hit {
                    let filtered = cache.get(&file.path).and_then(|cached| {
                        filter_rollups_for_window(
                            Some(file.path.clone()),
                            &cached.rollups,
                            &cached.malformed_slots,
                            hourly_window,
                            days,
                            since_day,
                            until_day,
                        )
                    });
                    live_entries.push((file.path, true, filtered));
                    continue;
                }
                match read_transcript(&file.path, provider) {
                    Some((records, malformed)) => {
                        let cached_entry = CachedFile::from_raw_records(
                            provider,
                            file.size,
                            file.mtime_ms,
                            records,
                            malformed,
                        );
                        let filtered = filter_rollups_for_window(
                            Some(file.path.clone()),
                            &cached_entry.rollups,
                            &cached_entry.malformed_slots,
                            hourly_window,
                            days,
                            since_day,
                            until_day,
                        );
                        cache.insert(file.path.clone(), cached_entry);
                        dirty = true;
                        live_entries.push((file.path, true, filtered));
                    }
                    None => {
                        scan.unread += 1;
                        let filtered = cache
                            .get(&file.path)
                            .filter(|cached| cached.provider == provider)
                            .and_then(|cached| {
                                filter_rollups_for_window(
                                    None,
                                    &cached.rollups,
                                    &cached.malformed_slots,
                                    hourly_window,
                                    days,
                                    since_day,
                                    until_day,
                                )
                            });
                        live_entries.push((file.path, false, filtered));
                    }
                }
            }
            if provider == UsageProviderKind::OpenCode {
                let db_path = dir.join("opencode.db");
                if let Some((size, mtime_ms)) = opencode::sqlite_fingerprint(&db_path) {
                    live.insert(db_path.clone());
                    let cached = cache
                        .get(&db_path)
                        .filter(|cached| cached.provider == UsageProviderKind::OpenCode);
                    if let Some(cached) = cached
                        && cached.size == size
                        && cached.mtime_ms == mtime_ms
                        && cached.opencode_cursor.is_some()
                        && !cached.opencode_has_pending
                    {
                        if let Some(filtered) = filter_rollups_for_window(
                            None,
                            &cached.rollups,
                            &cached.malformed_slots,
                            hourly_window,
                            days,
                            since_day,
                            until_day,
                        ) {
                            if filtered.straddles_hourly_boundary {
                                pending_opencode_db = Some(PendingOpenCodeDb {
                                    scan_index: scans.len(),
                                    db_path,
                                    size,
                                    mtime_ms,
                                    cache_hit: true,
                                });
                            } else {
                                scan.files.push(filtered);
                            }
                        }
                    } else {
                        pending_opencode_db = Some(PendingOpenCodeDb {
                            scan_index: scans.len(),
                            db_path,
                            size,
                            mtime_ms,
                            cache_hit: false,
                        });
                    }
                }
            }
        }
        // Include retained cache entries from deleted transcripts in deterministic path order.
        let mut retained_paths: Vec<PathBuf> = cache
            .iter()
            .filter(|(path, cached)| {
                cached.provider == provider
                    && cached.mtime_ms >= retained_since_ms as f64
                    && !live.contains(*path)
                    && path.starts_with(&dir)
            })
            .map(|(path, _)| path.clone())
            .collect();
        retained_paths.sort();

        if matches!(
            provider,
            UsageProviderKind::Claude | UsageProviderKind::Codex
        ) {
            let mut all_dir_paths: Vec<PathBuf> = live_entries
                .iter()
                .map(|(path, _, _)| path.clone())
                .collect();
            all_dir_paths.extend(retained_paths.iter().cloned());
            scan.shared_sessions = shared_sessions_for_directory(provider, cache, &all_dir_paths);
        }

        for (path, is_readable_live, filtered) in live_entries {
            if let Some(file_rollups) = filtered {
                scan.files.push(file_rollups);
            } else if is_readable_live
                && !scan.shared_sessions.is_empty()
                && cache
                    .get(&path)
                    .filter(|cached| cached.provider == provider)
                    .is_some_and(|cached| {
                        cached.rollups.iter().any(|rollup| {
                            rollup
                                .session_ids
                                .iter()
                                .any(|sid| scan.shared_sessions.contains(sid))
                        })
                    })
            {
                scan.files.push(FileRollups {
                    live_path: Some(path),
                    rollups: Vec::new(),
                    malformed: 0,
                    exact_records: None,
                    straddles_hourly_boundary: false,
                    force_raw_dedup: true,
                });
            }
        }

        for path in retained_paths {
            if let Some(cached) = cache.get(&path)
                && let Some(filtered) = filter_rollups_for_window(
                    None,
                    &cached.rollups,
                    &cached.malformed_slots,
                    hourly_window,
                    days,
                    since_day,
                    until_day,
                )
            {
                scan.files.push(filtered);
            }
        }
        scans.push(scan);
    }
    (scans, dirty, pending_opencode_db)
}

impl UsageService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            files: Mutex::new(None),
            rates: Mutex::new(RateState {
                table: Arc::new(RateTable::new()),
                fetched_at_ms: None,
                last_failed_at_ms: None,
                status: UsagePricingStatus::Unavailable,
                loaded_saved: false,
                checked_unlisted: HashSet::new(),
            }),
            http: Mutex::new(None),
        }
    }

    fn pricing_of(state: &RateState) -> UsagePricing {
        UsagePricing {
            status: state.status,
            source: LITELLM_RATES_URL.to_string(),
            fetched_at: state.fetched_at_ms.and_then(iso_from_ms),
            known_models: state.table.len() as u64,
        }
    }

    async fn http_client(&self) -> Option<reqwest::Client> {
        let mut guard = self.http.lock().await;
        if let Some(client) = guard.as_ref() {
            return Some(client.clone());
        }
        // reqwest is built without a bundled crypto provider; install ring once per process.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        match reqwest::Client::builder()
            .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
            .timeout(RATES_FETCH_TIMEOUT)
            .build()
        {
            Ok(client) => {
                *guard = Some(client.clone());
                Some(client)
            }
            Err(error) => {
                warn!(%error, "could not build the HTTP client for usage prices");
                None
            }
        }
    }

    async fn fetch_rate_document(&self, url: &str, accept: &str) -> Option<(Value, RateTable)> {
        let Some(client) = self.http_client().await else {
            return None;
        };
        let response = match client.get(url).header("accept", accept).send().await {
            Ok(response) if response.status().is_success() => response,
            Ok(response) => {
                warn!(status = %response.status(), url, "usage price download failed");
                return None;
            }
            Err(error) => {
                warn!(%error, url, "usage price download failed");
                return None;
            }
        };
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                warn!(%error, url, "usage price download failed");
                return None;
            }
        };
        let document = match serde_json::from_slice::<Value>(&bytes) {
            Ok(document) => document,
            Err(_) => return None,
        };
        let table = parse_rate_table(&document);
        if table.is_empty() {
            None
        } else {
            Some((document, table))
        }
    }

    fn load_saved_rates(&self, state: &mut RateState) {
        if state.loaded_saved {
            return;
        }
        state.loaded_saved = true;
        let Ok(bytes) = std::fs::read(self.data_dir.join(RATES_CACHE_FILE_NAME)) else {
            return;
        };
        let Ok(saved) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        let (Some(fetched_at_ms), Some(document)) = (
            saved.get("fetchedAtMs").and_then(Value::as_i64),
            saved.get("document"),
        ) else {
            return;
        };
        let table = parse_rate_table(document);
        if table.is_empty() {
            return;
        }
        state.table = Arc::new(table);
        state.fetched_at_ms = Some(fetched_at_ms);
        state.status = UsagePricingStatus::Cached;
    }

    /// Loads saved prices and downloads new ones when they are older than a day, or older than
    /// a minute when `force` is set. A failed download keeps the saved prices.
    async fn ensure_rates(&self, force: bool) -> (Arc<RateTable>, UsagePricing) {
        let mut state = self.rates.lock().await;
        self.load_saved_rates(&mut state);
        let now = now_ms();
        let max_age_ms = if force {
            RATES_REFRESH_FLOOR_MS
        } else {
            RATES_TTL_MS
        };
        let is_fresh_enough = state
            .fetched_at_ms
            .is_some_and(|fetched| now - fetched < max_age_ms);
        let failed_recently = state
            .last_failed_at_ms
            .is_some_and(|failed| now - failed < RATES_REFRESH_FLOOR_MS);
        if !is_fresh_enough && !failed_recently {
            let mut fetched = self
                .fetch_rate_document(LITELLM_RATES_URL, "application/json")
                .await;
            if fetched.is_none() {
                fetched = self
                    .fetch_rate_document(LITELLM_RATES_API_URL, "application/vnd.github.raw+json")
                    .await;
            }
            match fetched {
                Some((document, table)) => {
                    state.table = Arc::new(table);
                    state.fetched_at_ms = Some(now);
                    state.last_failed_at_ms = None;
                    state.status = UsagePricingStatus::Fresh;
                    match serde_json::to_vec(&json!({ "fetchedAtMs": now, "document": document })) {
                        Ok(bytes) => {
                            let path = self.data_dir.join(RATES_CACHE_FILE_NAME);
                            if let Err(error) = write_atomically(&path, &bytes) {
                                warn!(%error, "could not save usage prices");
                            }
                        }
                        Err(error) => warn!(%error, "could not encode usage prices"),
                    }
                }
                None => {
                    state.last_failed_at_ms = Some(now_ms());
                    if !state.table.is_empty() {
                        state.status = UsagePricingStatus::Cached;
                    }
                }
            }
        }
        (Arc::clone(&state.table), Self::pricing_of(&state))
    }

    /// Downloads prices now unless they were fetched in the last minute.
    pub async fn refresh_rates(&self) -> UsagePricing {
        self.ensure_rates(true).await.1
    }

    /// A stable random ID for this machine, saved in `data_dir`.
    fn host_id(&self) -> String {
        let path = self.data_dir.join(HOST_ID_FILE_NAME);
        if let Ok(saved) = std::fs::read_to_string(&path) {
            let saved = saved.trim();
            if !saved.is_empty() {
                return saved.to_string();
            }
        }
        let created = uuid::Uuid::new_v4().to_string();
        if let Err(error) = write_atomically(&path, created.as_bytes()) {
            warn!(%error, "could not save the usage host id");
        }
        created
    }

    /// Token and cost totals for one window, from the transcript directories in `directories`.
    pub async fn summary(
        &self,
        params: UsageSummaryParams,
        directories: UsageDirectories,
    ) -> Result<UsageSummary, UsageError> {
        let started = Instant::now();
        if params.since_day > params.until_day {
            return Err(UsageError::InvalidWindow(format!(
                "sinceDay '{}' is after untilDay '{}'",
                params.since_day, params.until_day
            )));
        }
        let (Some(since_day_ms), Some(_)) = (
            parse_day_start_ms(&params.since_day),
            parse_day_start_ms(&params.until_day),
        ) else {
            return Err(UsageError::InvalidWindow(
                "sinceDay and untilDay must be YYYY-MM-DD dates".to_string(),
            ));
        };
        let hourly_window = match params.resolution {
            Some(UsageResolution::Hour) => {
                let (Some(since_ms), Some(until_ms)) = (
                    parse_instant_ms(params.since_time.as_deref()),
                    parse_instant_ms(params.until_time.as_deref()),
                ) else {
                    return Err(UsageError::InvalidWindow(
                        "Hourly usage requires valid sinceTime and untilTime instants".to_string(),
                    ));
                };
                let duration_ms = until_ms - since_ms;
                if duration_ms <= 0 || duration_ms > MAX_HOURLY_WINDOW_MS {
                    return Err(UsageError::InvalidWindow(
                        "Hourly usage window must be greater than zero and at most 24 hours"
                            .to_string(),
                    ));
                }
                Some((since_ms, until_ms))
            }
            Some(UsageResolution::Day) | None => None,
        };

        let (mut rates, mut pricing) = self.ensure_rates(false).await;
        let now = now_ms();
        let window_start_ms = match hourly_window {
            Some((since_ms, _)) => since_ms,
            None => since_day_ms,
        } - MTIME_SLACK_MS;
        let retention_cutoff_ms = match params.retention_days {
            Some(days) => (now - i64::from(days) * DAY_MS).max(0),
            None => 0,
        };
        let retained_since_ms = window_start_ms.max(retention_cutoff_ms);
        let provider_dirs = [
            Some((UsageProviderKind::Claude, directories.claude_projects)),
            Some((UsageProviderKind::Codex, directories.codex_sessions)),
            Some((UsageProviderKind::OpenCode, directories.opencode_data)),
            Some((
                UsageProviderKind::Antigravity,
                directories.antigravity_brain,
            )),
            directories
                .subq_usage
                .map(|dir| (UsageProviderKind::Subq, dir)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();

        let mut files_guard = self.files.lock().await;
        let mut cache = match files_guard.take() {
            Some(cache) => cache,
            None => HashMap::new(),
        };
        let is_first_scan = cache.is_empty();
        let data_dir = self.data_dir.clone();
        let time_zone = params.time_zone.clone();
        let since_day = params.since_day.clone();
        let until_day = params.until_day.clone();
        let scanned = tokio::task::spawn_blocking(move || {
            let mut migrated = false;
            if is_first_scan {
                let (loaded, was_migrated) = load_scan_cache(&data_dir);
                cache = loaded;
                migrated = was_migrated;
            }
            let mut days = DayFormatter::new(&time_zone);
            let (scans, mut dirty, pending_opencode_db) = scan_directories(
                &mut cache,
                &provider_dirs,
                window_start_ms,
                retained_since_ms,
                hourly_window,
                &mut days,
                &since_day,
                &until_day,
            );
            dirty |= migrated;
            (cache, scans, dirty, pending_opencode_db)
        })
        .await;
        let (mut cache, mut scans, mut dirty, pending_opencode_db) = match scanned {
            Ok(result) => result,
            Err(error) => {
                return Err(UsageError::ScanFailed(format!(
                    "Usage scan stopped unexpectedly: {error}"
                )));
            }
        };
        if let Some(pending) = pending_opencode_db {
            let mut days = DayFormatter::new(&params.time_zone);
            let mut resolved_filtered: Option<FileRollups> = None;
            if pending.cache_hit {
                if let Some(cached) = cache
                    .get(&pending.db_path)
                    .filter(|cached| cached.provider == UsageProviderKind::OpenCode)
                {
                    resolved_filtered = filter_rollups_for_window(
                        None,
                        &cached.rollups,
                        &cached.malformed_slots,
                        hourly_window,
                        &mut days,
                        &params.since_day,
                        &params.until_day,
                    );
                }
            } else {
                let existing_cursor = cache
                    .get(&pending.db_path)
                    .filter(|cached| cached.provider == UsageProviderKind::OpenCode)
                    .and_then(|cached| cached.opencode_cursor.clone());
                match opencode::read_database_incremental(
                    &pending.db_path,
                    existing_cursor.as_ref(),
                    now,
                )
                .await
                {
                    Ok(delta) => {
                        let opencode_has_pending = !delta.pending_rollups.is_empty()
                            || !delta.pending_malformed.is_empty();
                        let (merged_rollups, merged_malformed) = if delta.reset_cache {
                            (delta.finalized_rollups, delta.finalized_malformed)
                        } else if let Some(existing) = cache
                            .get(&pending.db_path)
                            .filter(|cached| cached.provider == UsageProviderKind::OpenCode)
                        {
                            let mut builder = RollupBuilder::default();
                            for rollup in &existing.rollups {
                                builder.add_rollup(rollup.clone());
                            }
                            for rollup in delta.finalized_rollups {
                                builder.add_rollup(rollup);
                            }
                            let malformed_slots = merge_malformed_slots(
                                &existing.malformed_slots,
                                &delta.finalized_malformed,
                            );
                            (builder.finish(), malformed_slots)
                        } else {
                            (delta.finalized_rollups, delta.finalized_malformed)
                        };

                        // Combine persisted finalized rollups with any in-flight rows for this query.
                        let query_rollups = if delta.pending_rollups.is_empty() {
                            merged_rollups.clone()
                        } else {
                            let mut builder = RollupBuilder::default();
                            for rollup in &merged_rollups {
                                builder.add_rollup(rollup.clone());
                            }
                            for rollup in delta.pending_rollups {
                                builder.add_rollup(rollup);
                            }
                            builder.finish()
                        };
                        let query_malformed = if delta.pending_malformed.is_empty() {
                            merged_malformed.clone()
                        } else {
                            merge_malformed_slots(&merged_malformed, &delta.pending_malformed)
                        };

                        cache.insert(
                            pending.db_path.clone(),
                            CachedFile {
                                provider: UsageProviderKind::OpenCode,
                                size: pending.size,
                                mtime_ms: pending.mtime_ms,
                                rollups: merged_rollups,
                                malformed_slots: merged_malformed,
                                opencode_cursor: Some(delta.cursor),
                                opencode_has_pending,
                            },
                        );
                        dirty = true;
                        resolved_filtered = filter_rollups_for_window(
                            None,
                            &query_rollups,
                            &query_malformed,
                            hourly_window,
                            &mut days,
                            &params.since_day,
                            &params.until_day,
                        );
                    }
                    Err(error) => {
                        warn!(%error, "could not read OpenCode SQLite database; skipping");
                        if let Some(scan) = scans.get_mut(pending.scan_index) {
                            scan.unread += 1;
                            if let Some(cached) = cache
                                .get(&pending.db_path)
                                .filter(|cached| cached.provider == UsageProviderKind::OpenCode)
                                && let Some(filtered) = filter_rollups_for_window(
                                    None,
                                    &cached.rollups,
                                    &cached.malformed_slots,
                                    hourly_window,
                                    &mut days,
                                    &params.since_day,
                                    &params.until_day,
                                )
                            {
                                scan.files.push(filtered);
                            }
                        }
                    }
                }
            }

            if let Some(filtered) = resolved_filtered {
                let exact_result = if filtered.straddles_hourly_boundary
                    && let Some((since_ms, until_ms)) = hourly_window
                {
                    Some(
                        opencode::read_database_records_in_window(
                            &pending.db_path,
                            since_ms,
                            until_ms,
                        )
                        .await,
                    )
                } else {
                    None
                };
                if let Some(scan) = scans.get_mut(pending.scan_index) {
                    match exact_result {
                        Some(Ok((records, malformed))) => {
                            scan.files.push(FileRollups {
                                live_path: None,
                                rollups: Vec::new(),
                                malformed,
                                exact_records: Some(records),
                                straddles_hourly_boundary: false,
                                force_raw_dedup: false,
                            });
                        }
                        Some(Err(error)) => {
                            warn!(
                                %error,
                                "could not read OpenCode SQLite database for hourly boundary; using rollups"
                            );
                            scan.unread += 1;
                            scan.files.push(filtered);
                        }
                        None => {
                            scan.files.push(filtered);
                        }
                    }
                }
            }
        }
        if retention_cutoff_ms > 0 {
            let before = cache.len();
            cache.retain(|_, cached| cached.mtime_ms >= retention_cutoff_ms as f64);
            dirty |= cache.len() != before;
        }
        // Move `cache` into `spawn_blocking` and get it back to avoid cloning the whole HashMap
        // on every dirty cache flush.
        if dirty {
            let data_dir = self.data_dir.clone();
            match tokio::task::spawn_blocking(move || {
                save_scan_cache(&data_dir, &cache);
                cache
            })
            .await
            {
                Ok(returned_cache) => *files_guard = Some(returned_cache),
                Err(error) => {
                    warn!(%error, "usage scan cache flush task stopped unexpectedly");
                }
            }
        } else {
            *files_guard = Some(cache);
        }
        drop(files_guard);

        // A model the saved prices lack may be new; look once for a newer price list.
        let unlisted: Vec<String> = {
            let state = self.rates.lock().await;
            let mut models: HashSet<&str> = HashSet::new();
            for file in scans.iter().flat_map(|scan| scan.files.iter()) {
                for rollup in &file.rollups {
                    let model = canonical_model_name(&rollup.model, |name| {
                        params.model_aliases.get(name).map(String::as_str)
                    });
                    if !params.price_overrides.contains_key(model.trim()) {
                        models.insert(model);
                    }
                }
                if let Some(exact_records) = file.exact_records.as_ref() {
                    for record in exact_records {
                        let model = canonical_model_name(&record.model, |name| {
                            params.model_aliases.get(name).map(String::as_str)
                        });
                        if !params.price_overrides.contains_key(model.trim()) {
                            models.insert(model);
                        }
                    }
                }
            }
            models
                .into_iter()
                .filter(|model| {
                    !state.checked_unlisted.contains(*model) && is_unlisted_model(&rates, model)
                })
                .map(str::to_string)
                .collect()
        };
        if !unlisted.is_empty() {
            (rates, pricing) = self.ensure_rates(true).await;
            let mut state = self.rates.lock().await;
            state.checked_unlisted.extend(unlisted);
        }

        let host_id = self.host_id();
        let read_at = match iso_from_ms(now_ms()) {
            Some(read_at) => read_at,
            None => String::new(),
        };
        let aggregated = tokio::task::spawn_blocking(move || {
            let overrides = override_rates(&params.price_overrides);
            let aliases: HashMap<String, String> =
                params.model_aliases.clone().into_iter().collect();
            let mut aggregator = UsageAggregator::new(AggregatorOptions {
                time_zone: &params.time_zone,
                since_day: &params.since_day,
                until_day: &params.until_day,
                hourly_window,
                rates: &rates,
                overrides: &overrides,
                model_aliases: &aliases,
                model_filter: params.model_filter.as_ref(),
            });
            let mut sources = Vec::with_capacity(scans.len());
            for scan in &scans {
                let is_claude_or_codex = matches!(
                    scan.provider,
                    UsageProviderKind::Claude | UsageProviderKind::Codex
                );
                let mut live_covered_slots: HashSet<(String, i64, String)> = HashSet::new();
                let mut scanned_files = 0u64;
                let mut skipped_files = 0u64;
                let mut malformed_records = 0u64;
                let mut sessions: HashSet<String> = HashSet::new();
                let ordered_files =
                    scan.files
                        .iter()
                        .filter(|file| file.live_path.is_some() || file.exact_records.is_some())
                        .chain(scan.files.iter().filter(|file| {
                            file.live_path.is_none() && file.exact_records.is_none()
                        }));
                for file in ordered_files {
                    if let Some(exact_records) = file.exact_records.as_ref() {
                        malformed_records += file.malformed;
                        let mut any_counted = false;
                        for record in exact_records {
                            if aggregator.add(record, &scan.dir) {
                                any_counted = true;
                                if !record.session_id.is_empty() {
                                    sessions.insert(record.session_id.clone());
                                }
                            }
                        }
                        if any_counted || !exact_records.is_empty() {
                            scanned_files += 1;
                        } else if file.malformed > 0 {
                            skipped_files += 1;
                        }
                        continue;
                    }

                    if file.rollups.is_empty()
                        && !file.force_raw_dedup
                        && !(file.straddles_hourly_boundary && file.live_path.is_some())
                    {
                        malformed_records += file.malformed;
                        skipped_files += 1;
                        continue;
                    }

                    // Re-read raw lines on the fly ONLY when two Claude/Codex files share a
                    // session ID (forks/resumes) or when a rollup straddles an unaligned hourly
                    // boundary so deduplication and window bounds stay exact without retaining raw
                    // records in memory.
                    let shares_session = !scan.shared_sessions.is_empty()
                        && (file.force_raw_dedup
                            || file.rollups.iter().any(|rollup| {
                                rollup
                                    .session_ids
                                    .iter()
                                    .any(|sid| scan.shared_sessions.contains(sid))
                            }));
                    let needs_raw_read =
                        file.force_raw_dedup || file.straddles_hourly_boundary || shares_session;

                    if needs_raw_read
                        && let Some(live_path) = file.live_path.as_ref()
                        && let Some((raw_records, raw_malformed)) =
                            read_transcript(live_path, scan.provider)
                    {
                        let exact_malformed = if file.straddles_hourly_boundary
                            && let Some((since_ms, until_ms)) = hourly_window
                        {
                            raw_malformed
                                .iter()
                                .filter(|&&ts| ts >= since_ms && ts < until_ms)
                                .count() as u64
                        } else {
                            file.malformed
                        };
                        malformed_records += exact_malformed;

                        let mut occurrences: HashMap<String, u64> = HashMap::new();
                        let mut any_counted = false;
                        let mut any_in_exact_window = false;
                        for record in &raw_records {
                            if let Some((since_ms, until_ms)) = hourly_window
                                && record.timestamp_ms >= since_ms
                                && record.timestamp_ms < until_ms
                            {
                                any_in_exact_window = true;
                            }
                            if is_claude_or_codex
                                && !record.session_id.is_empty()
                                && scan.shared_sessions.contains(&record.session_id)
                            {
                                let canonical = canonical_model_name(&record.model, |name| {
                                    aliases.get(name).map(String::as_str)
                                })
                                .to_string();
                                live_covered_slots.insert((
                                    record.session_id.clone(),
                                    quarter_hour_slot(record.timestamp_ms),
                                    canonical,
                                ));
                            }
                            let counted = if scan.provider == UsageProviderKind::Codex
                                && scan.shared_sessions.contains(&record.session_id)
                            {
                                let key = shared_event_key(record);
                                let occurrence = occurrences.entry(key.clone()).or_insert(0);
                                *occurrence += 1;
                                let mut keyed = record.clone();
                                keyed.dedupe_key = Some(format!("{key}:{occurrence}"));
                                aggregator.add(&keyed, &scan.dir)
                            } else {
                                aggregator.add(record, &scan.dir)
                            };
                            if counted {
                                any_counted = true;
                                if !record.session_id.is_empty() {
                                    sessions.insert(record.session_id.clone());
                                }
                            }
                        }
                        if any_counted
                            || (!file.force_raw_dedup
                                && !file.rollups.is_empty()
                                && (!file.straddles_hourly_boundary || any_in_exact_window))
                        {
                            scanned_files += 1;
                        } else if file.rollups.is_empty()
                            && !file.force_raw_dedup
                            && exact_malformed > 0
                        {
                            skipped_files += 1;
                        }
                        continue;
                    }

                    malformed_records += file.malformed;
                    if file.rollups.is_empty() {
                        if !file.force_raw_dedup {
                            skipped_files += 1;
                        }
                        continue;
                    }
                    scanned_files += 1;
                    let is_deleted_retained = file.live_path.is_none();
                    for rollup in &file.rollups {
                        let canonical = canonical_model_name(&rollup.model, |name| {
                            aliases.get(name).map(String::as_str)
                        });
                        if is_deleted_retained
                            && is_claude_or_codex
                            && !rollup.session_ids.is_empty()
                            && rollup.session_ids.iter().all(|sid| {
                                scan.shared_sessions.contains(sid)
                                    && live_covered_slots.contains(&(
                                        sid.clone(),
                                        rollup.quarter_hour_slot,
                                        canonical.to_string(),
                                    ))
                            })
                        {
                            continue;
                        }
                        if file.live_path.is_some() && is_claude_or_codex {
                            for sid in &rollup.session_ids {
                                if scan.shared_sessions.contains(sid) {
                                    live_covered_slots.insert((
                                        sid.clone(),
                                        rollup.quarter_hour_slot,
                                        canonical.to_string(),
                                    ));
                                }
                            }
                        }
                        if aggregator.add_rollup(rollup, &scan.dir) {
                            for session_id in &rollup.session_ids {
                                if !session_id.is_empty() {
                                    sessions.insert(session_id.clone());
                                }
                            }
                        }
                    }
                }
                let mut messages: Vec<String> = Vec::new();
                if !scan.exists {
                    messages.push("No transcript directory on this environment.".to_string());
                }
                if scan.unread > 0 {
                    messages.push(format!(
                        "{} transcript path(s) could not be read; usage may be incomplete.",
                        scan.unread
                    ));
                }
                if malformed_records > 0 {
                    messages.push(format!(
                        "{malformed_records} usage record(s) did not add up and were skipped."
                    ));
                }
                let status = if !scan.exists && scanned_files == 0 {
                    UsageSourceStatus::Missing
                } else if scan.unread > 0 && scanned_files == 0 && skipped_files == 0 {
                    UsageSourceStatus::Failed
                } else if scan.unread > 0 || malformed_records > 0 {
                    UsageSourceStatus::Partial
                } else {
                    UsageSourceStatus::Ok
                };
                sources.push(UsageSource {
                    fingerprint: UsageSourceFingerprint {
                        host_id: host_id.clone(),
                        provider: scan.provider,
                        resolved_home_path: scan.dir.clone(),
                        volume_id: scan.volume_id.clone(),
                    },
                    status,
                    scanned_files,
                    skipped_files,
                    malformed_records,
                    distinct_sessions: sessions.len() as u64,
                    message: if messages.is_empty() {
                        None
                    } else {
                        Some(messages.join(" "))
                    },
                });
            }
            let buckets = aggregator.finish();
            UsageSummary {
                contract_version: USAGE_CONTRACT_VERSION,
                read_at,
                time_zone: params.time_zone,
                since_day: params.since_day,
                until_day: params.until_day,
                buckets,
                sources,
                pricing,
                scan_duration_ms: 0,
                model_filter: params.model_filter,
            }
        })
        .await;
        match aggregated {
            Ok(mut summary) => {
                summary.scan_duration_ms = started.elapsed().as_millis() as u64;
                Ok(summary)
            }
            Err(error) => Err(UsageError::ScanFailed(format!(
                "Usage totals stopped unexpectedly: {error}"
            ))),
        }
    }
}

/// Where the newest Codex limits are read from.
pub fn codex_sessions_dir(env: &BTreeMap<String, String>) -> PathBuf {
    UsageDirectories::from_env(env).codex_sessions
}

#[cfg(test)]
mod tests {
    use super::{RATES_CACHE_FILE_NAME, UsageDirectories, UsageService, now_ms};
    use crate::aggregate::DayFormatter;
    use kingscode_protocol::{
        UsageCostSource, UsageProviderKind, UsageResolution, UsageSourceStatus, UsageSummaryParams,
    };
    use serde_json::json;
    use sqlx::ConnectOptions;
    use sqlx::sqlite::SqliteConnectOptions;
    use std::collections::BTreeMap;
    use std::fs;
    use tempfile::tempdir;

    fn write_cached_rates(data_dir: &std::path::Path) {
        let doc = json!({
            "fetchedAtMs": now_ms(),
            "document": {
                "claude-opus-4-5": {
                    "input_cost_per_token": 0.000015,
                    "output_cost_per_token": 0.000075,
                    "cache_read_input_token_cost": 0.0000015
                },
                "gemini/gemini-2.5-pro": {
                    "input_cost_per_token": 0.00000125,
                    "output_cost_per_token": 0.00001
                }
            }
        });
        if let Err(error) = fs::write(data_dir.join(RATES_CACHE_FILE_NAME), doc.to_string()) {
            panic!("failed to write cached rates: {error}");
        }
    }

    #[tokio::test]
    async fn summary_scans_opencode_sqlite_and_antigravity_transcripts() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let opencode_dir = root.path().join("opencode");
        let antigravity_dir = root.path().join("antigravity_brain");
        for dir in [&data_dir, &opencode_dir, &antigravity_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        let db_path = opencode_dir.join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut conn)
        .await
        {
            panic!("create table failed: {error}");
        }
        // 2026-11-28T12:00:00Z = 1795867200000
        let msg_data = r#"{"model":{"id":"gemini-2.5-pro","providerID":"google"},"cost":0,"tokens":{"input":1000,"output":200,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795867200000}}"#;
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m1', 'ses_oc', 'assistant', 1, 1795867200000, 1795867200000, ?)",
        )
        .bind(msg_data)
        .execute(&mut conn)
        .await
        {
            panic!("insert failed: {error}");
        }
        drop(conn);

        let agy_logs = antigravity_dir
            .join("conv-abc")
            .join(".system_generated")
            .join("logs");
        if let Err(error) = fs::create_dir_all(&agy_logs) {
            panic!("create_dir_all agy failed: {error}");
        }
        let agy_line = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-28T14:00:00Z","model":"claude-opus-4-5-high","input_tokens":1000,"output_tokens":100,"cache_read_tokens":2000}"#;
        if let Err(error) = fs::write(agy_logs.join("transcript.jsonl"), format!("{agy_line}\n")) {
            panic!("write transcript.jsonl failed: {error}");
        }
        // Duplicate transcript_full.jsonl must be ignored so steps are never double-counted.
        if let Err(error) = fs::write(
            agy_logs.join("transcript_full.jsonl"),
            format!("{agy_line}\n"),
        ) {
            panic!("write transcript_full.jsonl failed: {error}");
        }

        let service = UsageService::new(data_dir);
        let summary = match service
            .summary(
                UsageSummaryParams {
                    since_day: "2026-11-28".to_string(),
                    until_day: "2026-11-28".to_string(),
                    time_zone: "UTC".to_string(),
                    resolution: None,
                    since_time: None,
                    until_time: None,
                    model_filter: None,
                    price_overrides: BTreeMap::new(),
                    model_aliases: BTreeMap::new(),
                    retention_days: None,
                },
                UsageDirectories {
                    claude_projects: root.path().join("missing_claude"),
                    codex_sessions: root.path().join("missing_codex"),
                    opencode_data: opencode_dir,
                    antigravity_brain: antigravity_dir,
                    subq_usage: Some(root.path().join("missing_subq")),
                },
            )
            .await
        {
            Ok(summary) => summary,
            Err(error) => panic!("summary failed: {error}"),
        };

        assert_eq!(summary.buckets.len(), 2);
        let oc_bucket = summary
            .buckets
            .iter()
            .find(|bucket| bucket.provider == UsageProviderKind::OpenCode);
        let Some(oc_bucket) = oc_bucket else {
            panic!("expected OpenCode bucket");
        };
        assert_eq!(oc_bucket.model, "gemini-2.5-pro");
        assert_eq!(oc_bucket.records, 1);
        assert_eq!(oc_bucket.cost_source, UsageCostSource::ModelPriced);

        let agy_bucket = summary
            .buckets
            .iter()
            .find(|bucket| bucket.provider == UsageProviderKind::Antigravity);
        let Some(agy_bucket) = agy_bucket else {
            panic!("expected Antigravity bucket");
        };
        assert_eq!(agy_bucket.model, "claude-opus-4-5");
        assert_eq!(agy_bucket.records, 1);
        assert_eq!(agy_bucket.totals.uncached_input_tokens, 1000);
        assert_eq!(agy_bucket.totals.cached_input_tokens, 2000);
        assert_eq!(agy_bucket.totals.output_tokens, 100);
        assert_eq!(agy_bucket.cost_source, UsageCostSource::ModelPriced);

        let oc_source = summary
            .sources
            .iter()
            .find(|source| source.fingerprint.provider == UsageProviderKind::OpenCode);
        assert_eq!(
            oc_source.map(|source| source.status),
            Some(UsageSourceStatus::Ok)
        );
        let agy_source = summary
            .sources
            .iter()
            .find(|source| source.fingerprint.provider == UsageProviderKind::Antigravity);
        assert_eq!(
            agy_source.map(|source| source.status),
            Some(UsageSourceStatus::Ok)
        );
    }

    #[tokio::test]
    async fn summary_scans_the_subq_usage_ledger() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let subq_dir = root.path().join("subq-usage");
        for dir in [&data_dir, &subq_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        // Two requests in one session; the second repeats the first's request id and must not
        // count twice through its dedupe key.
        let ledger = [
            r#"{"timestamp":"2026-11-28T12:00:00Z","model":"subq-savant-latest","request_id":"r1","prompt_tokens":1000,"completion_tokens":200,"cached_tokens":400,"cost_usd":0.000164}"#,
            r#"{"timestamp":"2026-11-28T12:05:00Z","model":"subq-savant-latest","request_id":"r2","prompt_tokens":500,"completion_tokens":100,"cached_tokens":0,"cost_usd":0.0001}"#,
            r#"{"timestamp":"2026-11-28T12:05:00Z","model":"subq-savant-latest","request_id":"r2","prompt_tokens":500,"completion_tokens":100,"cached_tokens":0,"cost_usd":0.0001}"#,
        ];
        if let Err(error) = fs::write(
            subq_dir.join("subq-session-1.jsonl"),
            format!("{}\n", ledger.join("\n")),
        ) {
            panic!("write ledger failed: {error}");
        }

        let service = UsageService::new(data_dir);
        let summary = match service
            .summary(
                UsageSummaryParams {
                    since_day: "2026-11-28".to_string(),
                    until_day: "2026-11-28".to_string(),
                    time_zone: "UTC".to_string(),
                    resolution: None,
                    since_time: None,
                    until_time: None,
                    model_filter: None,
                    price_overrides: BTreeMap::new(),
                    model_aliases: BTreeMap::new(),
                    retention_days: None,
                },
                UsageDirectories {
                    claude_projects: root.path().join("missing_claude"),
                    codex_sessions: root.path().join("missing_codex"),
                    opencode_data: root.path().join("missing_opencode"),
                    antigravity_brain: root.path().join("missing_agy"),
                    subq_usage: Some(subq_dir),
                },
            )
            .await
        {
            Ok(summary) => summary,
            Err(error) => panic!("summary failed: {error}"),
        };

        assert_eq!(summary.buckets.len(), 1);
        let Some(bucket) = summary.buckets.first() else {
            panic!("expected a SubQ bucket");
        };
        assert_eq!(bucket.provider, UsageProviderKind::Subq);
        assert_eq!(bucket.model, "subq-savant-latest");
        assert_eq!(bucket.records, 2);
        assert_eq!(bucket.sessions, 1);
        assert_eq!(bucket.totals.uncached_input_tokens, 1100);
        assert_eq!(bucket.totals.cached_input_tokens, 400);
        assert_eq!(bucket.totals.output_tokens, 300);
        assert_eq!(bucket.cost_source, UsageCostSource::ProviderReported);
        assert!((bucket.cost_usd - 0.000264).abs() < 1e-12);

        let subq_source = summary
            .sources
            .iter()
            .find(|source| source.fingerprint.provider == UsageProviderKind::Subq);
        assert_eq!(
            subq_source.map(|source| source.status),
            Some(UsageSourceStatus::Ok)
        );
        assert_eq!(subq_source.map(|source| source.distinct_sessions), Some(1));
    }

    #[tokio::test]
    async fn summary_reports_opencode_source_unavailable_when_db_is_locked() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let opencode_dir = root.path().join("opencode");
        for dir in [&data_dir, &opencode_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        let db_path = opencode_dir.join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut writer = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut writer)
        .await
        {
            panic!("create table failed: {error}");
        }
        if let Err(error) = sqlx::query("BEGIN EXCLUSIVE").execute(&mut writer).await {
            panic!("begin exclusive failed: {error}");
        }
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m1', 's1', 'assistant', 1, 1795867200000, 1795867200000, '{}')",
        )
        .execute(&mut writer)
        .await
        {
            panic!("insert failed: {error}");
        }

        let service = UsageService::new(data_dir);
        let summary = match service
            .summary(
                UsageSummaryParams {
                    since_day: "2026-11-28".to_string(),
                    until_day: "2026-11-28".to_string(),
                    time_zone: "UTC".to_string(),
                    resolution: None,
                    since_time: None,
                    until_time: None,
                    model_filter: None,
                    price_overrides: BTreeMap::new(),
                    model_aliases: BTreeMap::new(),
                    retention_days: None,
                },
                UsageDirectories {
                    claude_projects: root.path().join("missing_claude"),
                    codex_sessions: root.path().join("missing_codex"),
                    opencode_data: opencode_dir,
                    antigravity_brain: root.path().join("missing_agy"),
                    subq_usage: Some(root.path().join("missing_subq")),
                },
            )
            .await
        {
            Ok(summary) => summary,
            Err(error) => panic!("summary should not fail when db is locked: {error}"),
        };

        let oc_source = summary
            .sources
            .iter()
            .find(|source| source.fingerprint.provider == UsageProviderKind::OpenCode);
        assert_eq!(
            oc_source.map(|source| source.status),
            Some(UsageSourceStatus::Failed)
        );
        let _ = sqlx::query("ROLLBACK").execute(&mut writer).await;
    }

    #[tokio::test]
    async fn migrates_v1_scan_cache_to_v2_rollups_and_incrementally_updates_opencode() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let subq_dir = root.path().join("subq-usage");
        let opencode_dir = root.path().join("opencode");
        for dir in [&data_dir, &subq_dir, &opencode_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        // Seed a legacy v1 cache entry for a deleted SubQ transcript so migration must preserve it.
        let canonical_subq = match fs::canonicalize(&subq_dir) {
            Ok(path) => path,
            Err(_) => subq_dir.clone(),
        };
        let deleted_path = canonical_subq.join("deleted-session.jsonl");
        let legacy_cache = json!({
            "version": 1,
            "files": {
                deleted_path.to_string_lossy().to_string(): {
                    "provider": "subq",
                    "size": 123,
                    "mtimeMs": 1_795_867_200_000.0,
                    "records": [
                        {
                            "p": "subq",
                            "t": 1_795_867_200_000_i64,
                            "m": "subq-savant-latest",
                            "s": "deleted-session",
                            "u": {
                                "uncachedInputTokens": 400,
                                "cachedInputTokens": 100,
                                "cacheCreationTokens": 0,
                                "outputTokens": 50,
                                "reasoningTokens": 0
                            },
                            "c": 0.002,
                            "k": "subq:deleted-session:r1"
                        },
                        {
                            "p": "subq",
                            "t": 1_795_867_200_000_i64,
                            "m": "subq-savant-latest",
                            "s": "deleted-session",
                            "u": {
                                "uncachedInputTokens": 400,
                                "cachedInputTokens": 100,
                                "cacheCreationTokens": 0,
                                "outputTokens": 80,
                                "reasoningTokens": 0
                            },
                            "c": 0.002,
                            "k": "subq:deleted-session:r1"
                        }
                    ],
                    "malformed": []
                }
            }
        });
        if let Err(error) = fs::write(
            data_dir.join(crate::scan::SCAN_CACHE_FILE_NAME),
            legacy_cache.to_string(),
        ) {
            panic!("write v1 cache failed: {error}");
        }

        // Seed OpenCode DB with 1 completed message.
        let db_path = opencode_dir.join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut conn)
        .await
        {
            panic!("create table failed: {error}");
        }
        let msg1 = r#"{"model":{"id":"gemini-2.5-pro"},"cost":0,"tokens":{"input":1000,"output":100,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795867200000,"completed":1795867205000}}"#;
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m1', 'ses_oc', 'assistant', 1, 1795867200000, 1795867205000, ?)",
        )
        .bind(msg1)
        .execute(&mut conn)
        .await
        {
            panic!("insert m1 failed: {error}");
        }

        let service = UsageService::new(data_dir.clone());
        let make_params = || UsageSummaryParams {
            since_day: "2026-11-28".to_string(),
            until_day: "2026-11-28".to_string(),
            time_zone: "UTC".to_string(),
            resolution: None,
            since_time: None,
            until_time: None,
            model_filter: None,
            price_overrides: BTreeMap::new(),
            model_aliases: BTreeMap::new(),
            retention_days: None,
        };
        let make_dirs = || UsageDirectories {
            claude_projects: root.path().join("missing_claude"),
            codex_sessions: root.path().join("missing_codex"),
            opencode_data: opencode_dir.clone(),
            antigravity_brain: root.path().join("missing_agy"),
            subq_usage: Some(subq_dir.clone()),
        };

        let first = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("first summary failed: {error}"),
        };
        let subq_bucket = first
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::Subq);
        let Some(subq_bucket) = subq_bucket else {
            panic!("expected migrated v1 SubQ bucket");
        };
        // Duplicate r1 copies merged to max output (80) during v1->v2 migration.
        assert_eq!(subq_bucket.records, 1);
        assert_eq!(subq_bucket.totals.output_tokens, 80);

        // Verify cache on disk was upgraded to v2.
        let saved_raw = match fs::read_to_string(data_dir.join(crate::scan::SCAN_CACHE_FILE_NAME)) {
            Ok(raw) => raw,
            Err(error) => panic!("read upgraded cache failed: {error}"),
        };
        let saved_json: serde_json::Value = match serde_json::from_str(&saved_raw) {
            Ok(val) => val,
            Err(error) => panic!("parse upgraded cache failed: {error}"),
        };
        assert_eq!(saved_json.get("version").and_then(|v| v.as_u64()), Some(2));

        // Append a second OpenCode message and re-run summary; incremental cursor must accumulate
        // both m1 and m2 without double-counting m1.
        let msg2 = r#"{"model":{"id":"gemini-2.5-pro"},"cost":0,"tokens":{"input":2000,"output":250,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795867260000,"completed":1795867265000}}"#;
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m2', 'ses_oc', 'assistant', 2, 1795867260000, 1795867265000, ?)",
        )
        .bind(msg2)
        .execute(&mut conn)
        .await
        {
            panic!("insert m2 failed: {error}");
        }
        drop(conn);

        let second = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("second summary failed: {error}"),
        };
        let oc_bucket = second
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::OpenCode);
        let Some(oc_bucket) = oc_bucket else {
            panic!("expected OpenCode bucket");
        };
        assert_eq!(oc_bucket.records, 2);
        assert_eq!(oc_bucket.totals.uncached_input_tokens, 3000);
        assert_eq!(oc_bucket.totals.output_tokens, 350);
    }

    #[tokio::test]
    async fn unaligned_hourly_window_filters_exact_boundaries_for_jsonl_and_opencode_db() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let claude_dir = root.path().join("claude");
        let opencode_dir = root.path().join("opencode");
        for dir in [&data_dir, &claude_dir, &opencode_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        // Claude JSONL: 10:02 (out), 10:10 (in), 11:10 (out).
        let claude_lines = [
            r#"{"type":"assistant","timestamp":"2026-11-28T10:02:00Z","requestId":"r1","sessionId":"s_cl","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":11,"output_tokens":1}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-28T10:10:00Z","requestId":"r2","sessionId":"s_cl","message":{"id":"m2","model":"claude-opus-4-5","usage":{"input_tokens":100,"output_tokens":20}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-28T11:10:00Z","requestId":"r3","sessionId":"s_cl","message":{"id":"m3","model":"claude-opus-4-5","usage":{"input_tokens":22,"output_tokens":2}}}"#,
        ];
        if let Err(error) = fs::write(
            claude_dir.join("session.jsonl"),
            format!("{}\n", claude_lines.join("\n")),
        ) {
            panic!("write claude jsonl failed: {error}");
        }

        // OpenCode SQLite: 10:02 (out), 10:10 (in), 11:10 (out).
        let db_path = opencode_dir.join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut conn)
        .await
        {
            panic!("create table failed: {error}");
        }
        let oc_before = r#"{"model":{"id":"gemini-2.5-pro"},"cost":0,"tokens":{"input":33,"output":3,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795860120000,"completed":1795860120000}}"#;
        let oc_inside = r#"{"model":{"id":"gemini-2.5-pro"},"cost":0,"tokens":{"input":300,"output":40,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795860600000,"completed":1795860600000}}"#;
        let oc_after = r#"{"model":{"id":"gemini-2.5-pro"},"cost":0,"tokens":{"input":44,"output":4,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1795864200000,"completed":1795864200000}}"#;
        for (id, seq, tc, data) in [
            ("oc1", 1, 1_795_860_120_000_i64, oc_before),
            ("oc2", 2, 1_795_860_600_000_i64, oc_inside),
            ("oc3", 3, 1_795_864_200_000_i64, oc_after),
        ] {
            if let Err(error) = sqlx::query(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?, 'ses_oc', 'assistant', ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(seq)
            .bind(tc)
            .bind(tc)
            .bind(data)
            .execute(&mut conn)
            .await
            {
                panic!("insert failed: {error}");
            }
        }
        drop(conn);

        let service = UsageService::new(data_dir);
        let make_params = || UsageSummaryParams {
            since_day: "2026-11-28".to_string(),
            until_day: "2026-11-28".to_string(),
            time_zone: "UTC".to_string(),
            resolution: Some(UsageResolution::Hour),
            since_time: Some("2026-11-28T10:05:00Z".to_string()),
            until_time: Some("2026-11-28T11:05:00Z".to_string()),
            model_filter: None,
            price_overrides: BTreeMap::new(),
            model_aliases: BTreeMap::new(),
            retention_days: None,
        };
        let make_dirs = || UsageDirectories {
            claude_projects: claude_dir.clone(),
            codex_sessions: root.path().join("missing_codex"),
            opencode_data: opencode_dir.clone(),
            antigravity_brain: root.path().join("missing_agy"),
            subq_usage: Some(root.path().join("missing_subq")),
        };

        // Run twice: first cold (populates cache), second warm (hits cache with straddling slots).
        for run in 0..2 {
            let summary = match service.summary(make_params(), make_dirs()).await {
                Ok(summary) => summary,
                Err(error) => panic!("summary run {run} failed: {error}"),
            };
            assert_eq!(summary.buckets.len(), 2);

            let claude_bucket = summary
                .buckets
                .iter()
                .find(|b| b.provider == UsageProviderKind::Claude);
            let Some(claude_bucket) = claude_bucket else {
                panic!("expected Claude bucket on run {run}");
            };
            assert_eq!(claude_bucket.records, 1);
            assert_eq!(claude_bucket.totals.uncached_input_tokens, 100);
            assert_eq!(claude_bucket.totals.output_tokens, 20);

            let oc_bucket = summary
                .buckets
                .iter()
                .find(|b| b.provider == UsageProviderKind::OpenCode);
            let Some(oc_bucket) = oc_bucket else {
                panic!("expected OpenCode bucket on run {run}");
            };
            assert_eq!(oc_bucket.records, 1);
            assert_eq!(oc_bucket.totals.uncached_input_tokens, 300);
            assert_eq!(oc_bucket.totals.output_tokens, 40);
        }
    }

    #[tokio::test]
    async fn opencode_pending_message_survives_unchanged_fingerprint_until_finalized() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let opencode_dir = root.path().join("opencode");
        for dir in [&data_dir, &opencode_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        let recent_ms = now_ms() - 60_000;
        let today = DayFormatter::new("UTC").day(recent_ms);
        let db_path = opencode_dir.join("opencode.db");
        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite create failed: {error}"),
        };
        if let Err(error) = sqlx::query(
            "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL)",
        )
        .execute(&mut conn)
        .await
        {
            panic!("create table failed: {error}");
        }
        let pending_data = format!(
            r#"{{"model":{{"id":"gemini-2.5-pro"}},"cost":0,"tokens":{{"input":250,"output":25,"reasoning":0,"cache":{{"read":0,"write":0}}}},"time":{{"created":{recent_ms}}}}}"#
        );
        if let Err(error) = sqlx::query(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('m_pending', 'ses_oc', 'assistant', 1, ?, ?, ?)",
        )
        .bind(recent_ms)
        .bind(recent_ms)
        .bind(&pending_data)
        .execute(&mut conn)
        .await
        {
            panic!("insert pending failed: {error}");
        }
        drop(conn);

        let service = UsageService::new(data_dir.clone());
        let make_params = || UsageSummaryParams {
            since_day: today.clone(),
            until_day: today.clone(),
            time_zone: "UTC".to_string(),
            resolution: None,
            since_time: None,
            until_time: None,
            model_filter: None,
            price_overrides: BTreeMap::new(),
            model_aliases: BTreeMap::new(),
            retention_days: None,
        };
        let make_dirs = || UsageDirectories {
            claude_projects: root.path().join("missing_claude"),
            codex_sessions: root.path().join("missing_codex"),
            opencode_data: opencode_dir.clone(),
            antigravity_brain: root.path().join("missing_agy"),
            subq_usage: Some(root.path().join("missing_subq")),
        };

        // First scan observes the pending message and records opencodeHasPending in cache.
        let first = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("first summary failed: {error}"),
        };
        let Some(first_bucket) = first
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::OpenCode)
        else {
            panic!("expected OpenCode bucket on first scan");
        };
        assert_eq!(first_bucket.records, 1);
        assert_eq!(first_bucket.totals.uncached_input_tokens, 250);

        let canonical_db = match fs::canonicalize(&db_path) {
            Ok(path) => path,
            Err(_) => db_path.clone(),
        };
        let cache_raw = match fs::read_to_string(data_dir.join(crate::scan::SCAN_CACHE_FILE_NAME)) {
            Ok(raw) => raw,
            Err(error) => panic!("read cache failed: {error}"),
        };
        let cache_json: serde_json::Value = match serde_json::from_str(&cache_raw) {
            Ok(val) => val,
            Err(error) => panic!("parse cache failed: {error}"),
        };
        let db_key = canonical_db.to_string_lossy().into_owned();
        let has_pending_flag = cache_json
            .get("files")
            .and_then(|files| files.get(&db_key))
            .and_then(|entry| entry.get("opencodeHasPending"))
            .and_then(|val| val.as_bool());
        assert_eq!(has_pending_flag, Some(true));

        // Second scan with completely unchanged opencode.db (same size and mtime_ms) MUST still
        // include the uncompleted message rather than hitting stale cache without pending_rollups.
        let second = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("second summary failed: {error}"),
        };
        let Some(second_bucket) = second
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::OpenCode)
        else {
            panic!("expected OpenCode bucket on second scan");
        };
        assert_eq!(second_bucket.records, 1);
        assert_eq!(second_bucket.totals.uncached_input_tokens, 250);

        // Finalize the message with `completed` and higher tokens.
        let mut conn = match options.connect().await {
            Ok(conn) => conn,
            Err(error) => panic!("sqlite reopen failed: {error}"),
        };
        let completed_ms = recent_ms + 5_000;
        let done_data = format!(
            r#"{{"model":{{"id":"gemini-2.5-pro"}},"cost":0,"tokens":{{"input":500,"output":60,"reasoning":0,"cache":{{"read":0,"write":0}}}},"time":{{"created":{recent_ms},"completed":{completed_ms}}}}}"#
        );
        if let Err(error) =
            sqlx::query("UPDATE session_message SET data = ? WHERE id = 'm_pending'")
                .bind(&done_data)
                .execute(&mut conn)
                .await
        {
            panic!("update finalized failed: {error}");
        }
        drop(conn);

        let third = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("third summary failed: {error}"),
        };
        let Some(third_bucket) = third
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::OpenCode)
        else {
            panic!("expected OpenCode bucket on third scan");
        };
        assert_eq!(third_bucket.records, 1);
        assert_eq!(third_bucket.totals.uncached_input_tokens, 500);

        let cache_raw_after =
            match fs::read_to_string(data_dir.join(crate::scan::SCAN_CACHE_FILE_NAME)) {
                Ok(raw) => raw,
                Err(error) => panic!("read cache after finalize failed: {error}"),
            };
        let cache_json_after: serde_json::Value = match serde_json::from_str(&cache_raw_after) {
            Ok(val) => val,
            Err(error) => panic!("parse cache after finalize failed: {error}"),
        };
        let has_pending_after = cache_json_after
            .get("files")
            .and_then(|files| files.get(&db_key))
            .and_then(|entry| entry.get("opencodeHasPending"))
            .and_then(|val| val.as_bool());
        assert_eq!(has_pending_after, None);

        // Fourth scan hits cache cleanly and still returns the finalized tokens.
        let fourth = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("fourth summary failed: {error}"),
        };
        let Some(fourth_bucket) = fourth
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::OpenCode)
        else {
            panic!("expected OpenCode bucket on fourth scan");
        };
        assert_eq!(fourth_bucket.records, 1);
        assert_eq!(fourth_bucket.totals.uncached_input_tokens, 500);
    }

    #[tokio::test]
    async fn cross_file_dedup_suppresses_out_of_window_duplicate_without_inflating_scanned_files() {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let claude_dir = root.path().join("claude");
        for dir in [&data_dir, &claude_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        // File 1 emitted m1:r1 yesterday (before since_day = 2026-11-28).
        let file1 = r#"{"type":"assistant","timestamp":"2026-11-27T23:55:00Z","requestId":"r1","sessionId":"ses_shared","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":100,"output_tokens":10}}}"#;
        // File 2 (fork/resume) re-logged m1:r1 inside 2026-11-28 and also emitted a new m2:r2.
        let file2_lines = [
            r#"{"type":"assistant","timestamp":"2026-11-28T00:05:00Z","requestId":"r1","sessionId":"ses_shared","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":100,"output_tokens":10}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-28T00:10:00Z","requestId":"r2","sessionId":"ses_shared","message":{"id":"m2","model":"claude-opus-4-5","usage":{"input_tokens":200,"output_tokens":20}}}"#,
        ];
        if let Err(error) = fs::write(claude_dir.join("a-yesterday.jsonl"), format!("{file1}\n")) {
            panic!("write file1 failed: {error}");
        }
        if let Err(error) = fs::write(
            claude_dir.join("b-today.jsonl"),
            format!("{}\n", file2_lines.join("\n")),
        ) {
            panic!("write file2 failed: {error}");
        }

        let service = UsageService::new(data_dir);
        let make_params = || UsageSummaryParams {
            since_day: "2026-11-28".to_string(),
            until_day: "2026-11-28".to_string(),
            time_zone: "UTC".to_string(),
            resolution: None,
            since_time: None,
            until_time: None,
            model_filter: None,
            price_overrides: BTreeMap::new(),
            model_aliases: BTreeMap::new(),
            retention_days: None,
        };
        let make_dirs = || UsageDirectories {
            claude_projects: claude_dir.clone(),
            codex_sessions: root.path().join("missing_codex"),
            opencode_data: root.path().join("missing_opencode"),
            antigravity_brain: root.path().join("missing_agy"),
            subq_usage: Some(root.path().join("missing_subq")),
        };

        for run in 0..2 {
            let summary = match service.summary(make_params(), make_dirs()).await {
                Ok(summary) => summary,
                Err(error) => panic!("summary run {run} failed: {error}"),
            };
            let Some(bucket) = summary
                .buckets
                .iter()
                .find(|b| b.provider == UsageProviderKind::Claude)
            else {
                panic!("expected Claude bucket on run {run}");
            };
            assert_eq!(bucket.records, 1);
            assert_eq!(bucket.totals.uncached_input_tokens, 200);
            assert_eq!(bucket.totals.output_tokens, 20);

            let Some(source) = summary
                .sources
                .iter()
                .find(|s| s.fingerprint.provider == UsageProviderKind::Claude)
            else {
                panic!("expected Claude source on run {run}");
            };
            assert_eq!(source.scanned_files, 1);
        }
    }

    #[tokio::test]
    async fn deleted_retained_file_and_live_resumed_file_dedup_shared_slots_while_keeping_unique_slots()
     {
        let root = match tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("tempdir failed: {error}"),
        };
        let data_dir = root.path().join("data");
        let claude_dir = root.path().join("claude");
        for dir in [&data_dir, &claude_dir] {
            if let Err(error) = fs::create_dir_all(dir) {
                panic!("create_dir_all failed: {error}");
            }
        }
        write_cached_rates(&data_dir);

        // Scan 1: live file s1-part1 has slot 10:00 (k1) and slot 11:00 (k2).
        let part1_path = claude_dir.join("s1-part1.jsonl");
        let part1_lines = [
            r#"{"type":"assistant","timestamp":"2026-11-28T10:05:00Z","requestId":"r1","sessionId":"ses_resumed","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":100,"output_tokens":10}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-28T11:05:00Z","requestId":"r2","sessionId":"ses_resumed","message":{"id":"m2","model":"claude-opus-4-5","usage":{"input_tokens":200,"output_tokens":20}}}"#,
        ];
        if let Err(error) = fs::write(&part1_path, format!("{}\n", part1_lines.join("\n"))) {
            panic!("write part1 failed: {error}");
        }

        let service = UsageService::new(data_dir);
        let make_params = || UsageSummaryParams {
            since_day: "2026-11-28".to_string(),
            until_day: "2026-11-28".to_string(),
            time_zone: "UTC".to_string(),
            resolution: None,
            since_time: None,
            until_time: None,
            model_filter: None,
            price_overrides: BTreeMap::new(),
            model_aliases: BTreeMap::new(),
            retention_days: None,
        };
        let make_dirs = || UsageDirectories {
            claude_projects: claude_dir.clone(),
            codex_sessions: root.path().join("missing_codex"),
            opencode_data: root.path().join("missing_opencode"),
            antigravity_brain: root.path().join("missing_agy"),
            subq_usage: Some(root.path().join("missing_subq")),
        };

        let first = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("first summary failed: {error}"),
        };
        let Some(first_bucket) = first
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::Claude)
        else {
            panic!("expected Claude bucket on first scan");
        };
        assert_eq!(first_bucket.records, 2);
        assert_eq!(first_bucket.totals.uncached_input_tokens, 300);

        // Delete part1 (becomes a retained deleted cache entry) and create live resumed part2
        // overlapping slot 10:00 (k1) plus a unique slot 12:00 (k3).
        if let Err(error) = fs::remove_file(&part1_path) {
            panic!("remove part1 failed: {error}");
        }
        let part2_lines = [
            r#"{"type":"assistant","timestamp":"2026-11-28T10:05:00Z","requestId":"r1","sessionId":"ses_resumed","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":100,"output_tokens":10}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-28T12:05:00Z","requestId":"r3","sessionId":"ses_resumed","message":{"id":"m3","model":"claude-opus-4-5","usage":{"input_tokens":400,"output_tokens":40}}}"#,
        ];
        if let Err(error) = fs::write(
            claude_dir.join("s1-part2.jsonl"),
            format!("{}\n", part2_lines.join("\n")),
        ) {
            panic!("write part2 failed: {error}");
        }

        let second = match service.summary(make_params(), make_dirs()).await {
            Ok(summary) => summary,
            Err(error) => panic!("second summary failed: {error}"),
        };
        let Some(second_bucket) = second
            .buckets
            .iter()
            .find(|b| b.provider == UsageProviderKind::Claude)
        else {
            panic!("expected Claude bucket on second scan");
        };
        // k1 (100) counted once, k2 (200) preserved from deleted part1, k3 (400) from live part2.
        assert_eq!(second_bucket.records, 3);
        assert_eq!(second_bucket.totals.uncached_input_tokens, 700);
        assert_eq!(second_bucket.totals.output_tokens, 70);
    }
}
