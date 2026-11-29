//! Usage tracking for the Usage page: scans Claude Code and Codex transcripts on this machine,
//! prices each model call with LiteLLM's published rates (or the user's overrides), and
//! buckets tokens and cost by day or hour. Also reads the account limits Codex last reported.

mod aggregate;
mod claude;
mod codex;
mod pricing;
mod records;
mod scan;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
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
use crate::records::UsageRecord;
use crate::scan::{
    CachedFile, directory_volume_id, list_transcript_files, load_scan_cache, read_transcript,
    save_scan_cache, write_atomically,
};

pub use crate::codex::read_codex_usage_limits;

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

/// Transcript directories for each provider, from the agent environment.
pub struct UsageDirectories {
    pub claude_projects: PathBuf,
    pub codex_sessions: PathBuf,
}

impl UsageDirectories {
    /// Honors `CLAUDE_CONFIG_DIR` and `CODEX_HOME`, defaulting under `HOME`.
    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        let home = match env.get("HOME").filter(|home| !home.trim().is_empty()) {
            Some(home) => PathBuf::from(home),
            None => match std::env::var_os("HOME") {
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
        }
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

/// Records of one transcript that matter for the requested window.
struct FileRecords {
    records: Vec<UsageRecord>,
    malformed: u64,
}

struct DirectoryScan {
    provider: UsageProviderKind,
    dir: String,
    volume_id: String,
    exists: bool,
    files: Vec<FileRecords>,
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

/// Codex session IDs whose records appear in more than one rollout (forks and resumes).
fn sessions_shared_across_files(scans: &[DirectoryScan]) -> HashSet<String> {
    let mut first_file: HashMap<&str, usize> = HashMap::new();
    let mut shared: HashSet<String> = HashSet::new();
    let codex_files = scans
        .iter()
        .filter(|scan| scan.provider == UsageProviderKind::Codex)
        .flat_map(|scan| scan.files.iter());
    for (index, file) in codex_files.enumerate() {
        for record in &file.records {
            if record.session_id.is_empty() {
                continue;
            }
            match first_file.get(record.session_id.as_str()) {
                None => {
                    first_file.insert(record.session_id.as_str(), index);
                }
                Some(first) if *first != index => {
                    shared.insert(record.session_id.clone());
                }
                Some(_) => {}
            }
        }
    }
    shared
}

/// Scans every directory, reusing cached files whose size and mtime are unchanged and keeping
/// cached files that no longer exist when they are newer than `retained_since_ms`.
fn scan_directories(
    cache: &mut HashMap<PathBuf, CachedFile>,
    directories: &[(UsageProviderKind, PathBuf)],
    window_start_ms: i64,
    retained_since_ms: i64,
    in_window: &mut dyn FnMut(i64) -> bool,
) -> (Vec<DirectoryScan>, bool) {
    let mut dirty = false;
    let mut scans = Vec::new();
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
            unread: 0,
        };
        let mut live: HashSet<PathBuf> = HashSet::new();
        let mut all_records: Vec<(Vec<UsageRecord>, Vec<i64>)> = Vec::new();
        if scan.exists {
            let listing = list_transcript_files(&dir, window_start_ms as f64);
            scan.unread += listing.failed_paths;
            for file in listing.files {
                live.insert(file.path.clone());
                let cached = cache
                    .get(&file.path)
                    .filter(|cached| cached.provider == provider);
                if let Some(cached) = cached
                    && cached.size == file.size
                    && cached.mtime_ms == file.mtime_ms
                {
                    all_records.push((cached.records.clone(), cached.malformed.clone()));
                    continue;
                }
                match read_transcript(&file.path, provider) {
                    Some((records, malformed)) => {
                        all_records.push((records.clone(), malformed.clone()));
                        cache.insert(
                            file.path,
                            CachedFile {
                                provider,
                                size: file.size,
                                mtime_ms: file.mtime_ms,
                                records,
                                malformed,
                            },
                        );
                        dirty = true;
                    }
                    None => {
                        scan.unread += 1;
                        if let Some(cached) = cached {
                            all_records.push((cached.records.clone(), cached.malformed.clone()));
                        }
                    }
                }
            }
        }
        for (path, cached) in cache.iter() {
            if cached.provider == provider
                && cached.mtime_ms >= retained_since_ms as f64
                && !live.contains(path)
                && path.starts_with(&dir)
            {
                all_records.push((cached.records.clone(), cached.malformed.clone()));
            }
        }
        for (records, malformed) in all_records {
            // Keyed records outside the window still decide which copy of a message counts.
            let records: Vec<UsageRecord> = records
                .into_iter()
                .filter(|record| record.dedupe_key.is_some() || in_window(record.timestamp_ms))
                .collect();
            let malformed = malformed
                .into_iter()
                .filter(|timestamp| in_window(*timestamp))
                .count() as u64;
            if records.is_empty() && malformed == 0 {
                continue;
            }
            scan.files.push(FileRecords { records, malformed });
        }
        scans.push(scan);
    }
    (scans, dirty)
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
        let provider_dirs = vec![
            (UsageProviderKind::Claude, directories.claude_projects),
            (UsageProviderKind::Codex, directories.codex_sessions),
        ];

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
            if is_first_scan {
                cache = load_scan_cache(&data_dir);
            }
            let mut days = DayFormatter::new(&time_zone);
            let mut in_window = |timestamp_ms: i64| match hourly_window {
                Some((since_ms, until_ms)) => timestamp_ms >= since_ms && timestamp_ms < until_ms,
                None => {
                    let day = days.day(timestamp_ms);
                    day >= since_day && day <= until_day
                }
            };
            let (scans, mut dirty) = scan_directories(
                &mut cache,
                &provider_dirs,
                window_start_ms,
                retained_since_ms,
                &mut in_window,
            );
            if retention_cutoff_ms > 0 {
                let before = cache.len();
                cache.retain(|_, cached| cached.mtime_ms >= retention_cutoff_ms as f64);
                dirty |= cache.len() != before;
            }
            if dirty {
                save_scan_cache(&data_dir, &cache);
            }
            (cache, scans)
        })
        .await;
        let (cache, scans) = match scanned {
            Ok(result) => result,
            Err(error) => {
                return Err(UsageError::ScanFailed(format!(
                    "Usage scan stopped unexpectedly: {error}"
                )));
            }
        };
        *files_guard = Some(cache);
        drop(files_guard);

        // A model the saved prices lack may be new; look once for a newer price list.
        let unlisted: Vec<String> = {
            let state = self.rates.lock().await;
            let mut models: HashSet<&str> = HashSet::new();
            for record in scans
                .iter()
                .flat_map(|scan| scan.files.iter())
                .flat_map(|file| file.records.iter())
            {
                let model = match params.model_aliases.get(&record.model) {
                    Some(alias) => alias.as_str(),
                    None => record.model.as_str(),
                };
                if !params.price_overrides.contains_key(model.trim()) {
                    models.insert(model);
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
            let shared_sessions = sessions_shared_across_files(&scans);
            let mut sources = Vec::with_capacity(scans.len());
            for scan in &scans {
                let mut scanned_files = 0u64;
                let mut skipped_files = 0u64;
                let mut malformed_records = 0u64;
                let mut sessions: HashSet<&str> = HashSet::new();
                for file in &scan.files {
                    malformed_records += file.malformed;
                    if file.records.is_empty() {
                        skipped_files += 1;
                        continue;
                    }
                    scanned_files += 1;
                    let mut occurrences: HashMap<String, u64> = HashMap::new();
                    for record in &file.records {
                        let counted = if scan.provider == UsageProviderKind::Codex
                            && shared_sessions.contains(&record.session_id)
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
                        if counted && !record.session_id.is_empty() {
                            sessions.insert(record.session_id.as_str());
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
