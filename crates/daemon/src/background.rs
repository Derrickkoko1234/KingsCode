//! Background activity the daemon runs on its own (Settings → Maintenance): a sleep inhibitor
//! while agents work, periodic `git fetch` for open repositories, power-aware pausing, and
//! continuing threads a restart interrupted. Policies come from the UI's server settings blob
//! (`system.ui_settings_set`), read with the same defaults the UI applies.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kingscode_core::CoreStore;
use kingscode_protocol::{SystemBackgroundStatus, ThreadStatus, TurnStatus};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::process::{Child, Command};
use tracing::{info, warn};

use crate::DaemonState;

/// Settings key holding the threads that were working when the daemon last shut down.
const CONTINUE_AFTER_RESTART_KEY: &str = "continue_after_restart";
/// What a continued thread is told when it picks up again.
pub const RESTART_CONTINUATION_PROMPT: &str = "KingsCode restarted while you were working, so your last turn was interrupted. Continue where you left off.";
/// Floor on host power polling cadence (`pmset` / `ioreg` on macOS) so subprocesses never run
/// faster than once per minute.
pub const MIN_POWER_MONITOR_INTERVAL: Duration = Duration::from_secs(60);
/// Floor on periodic background `git fetch` cadence to prevent tight fetch loops while still
/// honoring explicit user overrides down to 5s.
pub const MIN_GIT_FETCH_INTERVAL: Duration = Duration::from_secs(5);
/// How long a compacted turn id is remembered (covers the 60-minute prompt cache window for
/// both the original turn and the compaction turn itself, with headroom).
pub const COMPACTED_TURNS_RETENTION_MS: i64 = 3 * 60 * 60_000;
/// Upper bound on retained compacted turn ids; oldest entries are evicted past this cap.
pub const MAX_COMPACTED_TURNS: usize = 1_024;

/// The UI's server settings, read with the UI's defaults.
#[derive(Debug, Clone, Default)]
pub struct UiSettingsView(Value);

/// A resolved background activity profile (`resolveBackgroundActivitySettings` in the UI).
///
/// Built-in preset intervals:
/// - `balanced` (default): 180s `git_fetch_interval`, 5m `provider_health_interval`,
///   60s `power_monitor_active_interval`, 5m `power_monitor_idle_interval`.
/// - `performance`: 60s `git_fetch_interval`, 60s `provider_health_interval`,
///   60s `power_monitor_active_interval`, 120s `power_monitor_idle_interval`.
/// - `battery-saver`: disabled (`0s`) `git_fetch_interval`, 15m `provider_health_interval`,
///   60s `power_monitor_active_interval`, 10m `power_monitor_idle_interval`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundPolicy {
    pub git_fetch_interval: Duration,
    pub provider_health_interval: Duration,
    pub power_monitor_active_interval: Duration,
    pub power_monitor_idle_interval: Duration,
    pub pause_when_host_locked: bool,
    pub pause_when_host_low_power: bool,
    pub pause_when_on_battery: bool,
}

impl BackgroundPolicy {
    /// Returns the preset [`BackgroundPolicy`] for `profile` (`"performance"`, `"battery-saver"`,
    /// or `"balanced"` fallback): 180s fetch for `balanced`, 60s fetch for `performance`, and 60s
    /// active power probe interval across all presets.
    fn preset(profile: &str) -> Self {
        match profile {
            "performance" => Self {
                git_fetch_interval: Duration::from_secs(60),
                provider_health_interval: Duration::from_secs(60),
                power_monitor_active_interval: Duration::from_secs(60),
                power_monitor_idle_interval: Duration::from_secs(120),
                pause_when_host_locked: true,
                pause_when_host_low_power: false,
                pause_when_on_battery: false,
            },
            "battery-saver" => Self {
                git_fetch_interval: Duration::ZERO,
                provider_health_interval: Duration::from_secs(15 * 60),
                power_monitor_active_interval: Duration::from_secs(60),
                power_monitor_idle_interval: Duration::from_secs(10 * 60),
                pause_when_host_locked: true,
                pause_when_host_low_power: true,
                pause_when_on_battery: true,
            },
            _ => Self {
                git_fetch_interval: Duration::from_secs(180),
                provider_health_interval: Duration::from_secs(5 * 60),
                power_monitor_active_interval: Duration::from_secs(60),
                power_monitor_idle_interval: Duration::from_secs(5 * 60),
                pause_when_host_locked: true,
                pause_when_host_low_power: true,
                pause_when_on_battery: false,
            },
        }
    }
}

impl UiSettingsView {
    pub fn new(value: Option<Value>) -> Self {
        match value {
            Some(value) => Self(value),
            None => Self(Value::Null),
        }
    }

    pub async fn load(store: &CoreStore) -> Self {
        match store.get_ui_settings().await {
            Ok(value) => Self::new(value),
            Err(err) => {
                warn!(error = %err, "could not read UI settings; using defaults");
                Self::default()
            }
        }
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.0.get(key).and_then(Value::as_bool) {
            Some(value) => value,
            None => default,
        }
    }

    pub fn value(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// The background activity profile with custom overrides applied.
    pub fn background_policy(&self) -> BackgroundPolicy {
        let activity = self.0.get("backgroundActivity");
        let profile = activity
            .and_then(|value| value.get("profile"))
            .and_then(Value::as_str);
        let base = match profile {
            Some("custom") => activity
                .and_then(|value| value.get("baseProfile"))
                .and_then(Value::as_str),
            other => other,
        };
        let mut policy = BackgroundPolicy::preset(match base {
            Some(name) => name,
            None => "balanced",
        });
        if profile == Some("custom")
            && let Some(overrides) = activity.and_then(|value| value.get("overrides"))
        {
            let millis = |key: &str| {
                overrides
                    .get(key)
                    .and_then(Value::as_f64)
                    .filter(|ms| ms.is_finite() && *ms >= 0.0)
                    .map(|ms| Duration::from_millis(ms as u64))
            };
            let flag = |key: &str| overrides.get(key).and_then(Value::as_bool);
            if let Some(value) = millis("automaticGitFetchInterval") {
                policy.git_fetch_interval = value;
            }
            if let Some(value) = millis("providerHealthRefreshInterval") {
                policy.provider_health_interval = value;
            }
            if let Some(value) = millis("hostPowerMonitorActiveInterval") {
                policy.power_monitor_active_interval = value;
            }
            if let Some(value) = millis("hostPowerMonitorIdleInterval") {
                policy.power_monitor_idle_interval = value;
            }
            if let Some(value) = flag("pauseWhenHostLocked") {
                policy.pause_when_host_locked = value;
            }
            if let Some(value) = flag("pauseWhenHostLowPower") {
                policy.pause_when_host_low_power = value;
            }
            if let Some(value) = flag("pauseWhenOnBattery") {
                policy.pause_when_on_battery = value;
            }
        }
        policy
    }
}

/// The host's power state, as far as the platform tools tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerState {
    pub on_battery: bool,
    pub low_power: bool,
    pub locked: bool,
}

async fn command_stdout(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    kingscode_env::shell::hide_console_window(&mut cmd);
    let output = cmd.args(args).kill_on_drop(true).output();
    match tokio::time::timeout(Duration::from_secs(5), output).await {
        Ok(Ok(out)) if out.status.success() => {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        _ => None,
    }
}

/// Parses `pmset -g batt`, `pmset -g` and `ioreg -n Root -d1` output (macOS).
pub fn parse_macos_power(batt: &str, settings: &str, ioreg: &str) -> PowerState {
    PowerState {
        on_battery: batt.contains("'Battery Power'"),
        low_power: settings.lines().any(|line| {
            let mut parts = line.split_whitespace();
            parts.next() == Some("lowpowermode") && parts.next() == Some("1")
        }),
        locked: ioreg.contains("\"CGSSessionScreenIsLocked\"=Yes"),
    }
}

pub async fn read_power_state() -> PowerState {
    read_power_state_for_policy(&BackgroundPolicy {
        git_fetch_interval: Duration::ZERO,
        provider_health_interval: Duration::ZERO,
        power_monitor_active_interval: MIN_POWER_MONITOR_INTERVAL,
        power_monitor_idle_interval: MIN_POWER_MONITOR_INTERVAL,
        pause_when_host_locked: true,
        pause_when_host_low_power: true,
        pause_when_on_battery: true,
    })
    .await
}

/// Polls only the host power signals enabled in `policy`, avoiding unnecessary `pmset` / `ioreg`
/// subprocesses when the corresponding pause flags are off.
pub async fn read_power_state_for_policy(policy: &BackgroundPolicy) -> PowerState {
    if !policy.pause_when_on_battery
        && !policy.pause_when_host_low_power
        && !policy.pause_when_host_locked
    {
        return PowerState::default();
    }
    if cfg!(target_os = "macos") {
        let batt = if policy.pause_when_on_battery {
            command_stdout("pmset", &["-g", "batt"]).await
        } else {
            None
        };
        let settings = if policy.pause_when_host_low_power {
            command_stdout("pmset", &["-g"]).await
        } else {
            None
        };
        let ioreg = if policy.pause_when_host_locked {
            command_stdout("ioreg", &["-n", "Root", "-d1"]).await
        } else {
            None
        };
        let text = |value: &Option<String>| match value {
            Some(text) => text.clone(),
            None => String::new(),
        };
        return parse_macos_power(&text(&batt), &text(&settings), &text(&ioreg));
    }
    if cfg!(target_os = "linux") {
        let mut state = PowerState::default();
        if policy.pause_when_on_battery
            && let Ok(entries) = std::fs::read_dir("/sys/class/power_supply")
        {
            let mut has_mains = false;
            let mut mains_online = false;
            for entry in entries.flatten() {
                let path = entry.path();
                let read = |name: &str| match std::fs::read_to_string(path.join(name)) {
                    Ok(text) => text.trim().to_string(),
                    Err(_) => String::new(),
                };
                if read("type") == "Mains" {
                    has_mains = true;
                    if read("online") == "1" {
                        mains_online = true;
                    }
                }
            }
            state.on_battery = has_mains && !mains_online;
        }
        if policy.pause_when_host_low_power
            && let Some(profile) = command_stdout("powerprofilesctl", &["get"]).await
        {
            state.low_power = profile.trim() == "power-saver";
        }
        if policy.pause_when_host_locked
            && let Ok(session) = std::env::var("XDG_SESSION_ID")
            && let Some(out) =
                command_stdout("loginctl", &["show-session", &session, "-p", "LockedHint"]).await
        {
            state.locked = out.trim() == "LockedHint=yes";
        }
        return state;
    }
    PowerState::default()
}

/// Why background work is paused, or empty when it runs.
pub fn pause_reasons(policy: &BackgroundPolicy, power: &PowerState) -> Vec<String> {
    let mut reasons = Vec::new();
    if policy.pause_when_on_battery && power.on_battery {
        reasons.push("on_battery".to_string());
    }
    if policy.pause_when_host_low_power && power.low_power {
        reasons.push("low_power".to_string());
    }
    if policy.pause_when_host_locked && power.locked {
        reasons.push("locked".to_string());
    }
    reasons
}

/// Holds an OS sleep inhibitor while any agent turn runs and "Keep awake while agents work" is
/// on: `caffeinate` on macOS, `systemd-inhibit` on Linux, and `SetThreadExecutionState` through
/// PowerShell on Windows. Each helper also exits when the daemon process does.
pub struct SleepInhibitor {
    enabled: AtomicBool,
    active_turns: Mutex<usize>,
    child: Mutex<Option<Child>>,
}

impl Default for SleepInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepInhibitor {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            active_turns: Mutex::new(0),
            child: Mutex::new(None),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        self.update();
    }

    pub fn set_active_turns(&self, active: usize) {
        *self.active_turns.lock() = active;
        self.update();
    }

    pub fn is_holding(&self) -> bool {
        self.child.lock().is_some()
    }

    fn update(&self) {
        let want = self.enabled.load(Ordering::SeqCst) && *self.active_turns.lock() > 0;
        let mut child = self.child.lock();
        if want && child.is_none() {
            *child = spawn_inhibitor();
        } else if !want && let Some(mut running) = child.take() {
            let _ = running.start_kill();
        }
    }
}

fn spawn_inhibitor() -> Option<Child> {
    let pid = std::process::id().to_string();
    let mut command = if cfg!(target_os = "macos") {
        let mut cmd = Command::new("caffeinate");
        cmd.args(["-i", "-w", &pid]);
        cmd
    } else if cfg!(target_os = "linux") {
        let mut cmd = Command::new("systemd-inhibit");
        cmd.args([
            "--what=idle:sleep",
            "--who=KingsCode",
            "--why=Agents are working",
            "--mode=block",
            "tail",
            &format!("--pid={pid}"),
            "-f",
            "/dev/null",
        ]);
        cmd
    } else if cfg!(target_os = "windows") {
        let script = format!(
            "$s='[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint f);'; \
             $t=Add-Type -MemberDefinition $s -Name P -Namespace KingsCode -PassThru; \
             $null=$t::SetThreadExecutionState(0x80000001); Wait-Process -Id {pid}"
        );
        let mut cmd = Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ]);
        cmd
    } else {
        return None;
    };
    kingscode_env::shell::hide_console_window(&mut command);
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    match command.spawn() {
        Ok(child) => Some(child),
        Err(err) => {
            warn!(error = %err, "could not start the sleep inhibitor");
            None
        }
    }
}

/// Generation-tagged cache entry so a cold `ui_settings` load cannot overwrite a concurrent
/// `invalidate_ui_settings` or `set_cached_ui_settings` update.
#[derive(Default)]
struct UiSettingsCache {
    generation: u64,
    value: Option<UiSettingsView>,
}

/// Latest background state, for `system.background_status`.
#[derive(Default)]
pub struct BackgroundState {
    pub power: Mutex<PowerState>,
    pub paused_reasons: Mutex<Vec<String>>,
    pub last_fetch_ms: Mutex<Option<i64>>,
    /// Turns idle compaction already answered (`turn_id -> recorded_at_ms`), bounded by TTL and
    /// max entry count so each idle stretch compacts once without unbounded growth.
    pub compacted_turns: Mutex<HashMap<String, i64>>,
    /// Cached UI settings blob populated on demand and invalidated on `apply_ui_settings`.
    ui_settings_cache: Mutex<UiSettingsCache>,
}

impl BackgroundState {
    /// Returns the cached [`UiSettingsView`], loading from SQLite only on a cold/invalidated cache.
    pub async fn ui_settings(&self, store: &CoreStore) -> UiSettingsView {
        self.ui_settings_with(|| UiSettingsView::load(store)).await
    }

    async fn ui_settings_with<F, Fut>(&self, loader: F) -> UiSettingsView
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = UiSettingsView>,
    {
        let observed_generation = {
            let guard = self.ui_settings_cache.lock();
            if let Some(ref cached) = guard.value {
                return cached.clone();
            }
            guard.generation
        };
        let loaded = loader().await;
        let mut guard = self.ui_settings_cache.lock();
        if guard.generation == observed_generation {
            guard.value = Some(loaded.clone());
        }
        loaded
    }

    /// Replaces the cached [`UiSettingsView`] with `view`.
    pub fn set_cached_ui_settings(&self, view: UiSettingsView) {
        let mut guard = self.ui_settings_cache.lock();
        guard.generation = guard.generation.wrapping_add(1);
        guard.value = Some(view);
    }

    /// Clears the cached [`UiSettingsView`] so the next read reloads from SQLite.
    pub fn invalidate_ui_settings(&self) {
        let mut guard = self.ui_settings_cache.lock();
        guard.generation = guard.generation.wrapping_add(1);
        guard.value = None;
    }

    /// Returns whether `turn_id` was already recorded as compacted.
    pub fn is_turn_compacted(&self, turn_id: &str) -> bool {
        self.compacted_turns.lock().contains_key(turn_id)
    }

    /// Records `turn_id` as compacted at `now_ms`, pruning expired entries and enforcing
    /// [`MAX_COMPACTED_TURNS`].
    pub fn record_compacted_turn(&self, turn_id: String, now_ms: i64) {
        self.record_compacted_turn_with_limit(turn_id, now_ms, MAX_COMPACTED_TURNS);
    }

    fn record_compacted_turn_with_limit(&self, turn_id: String, now_ms: i64, max_entries: usize) {
        let cap = max_entries.max(1);
        let mut guard = self.compacted_turns.lock();
        guard.retain(|_, recorded_at| {
            now_ms.saturating_sub(*recorded_at) < COMPACTED_TURNS_RETENTION_MS
        });
        guard.insert(turn_id, now_ms);
        while guard.len() > cap {
            let oldest_key = guard
                .iter()
                .min_by_key(|(_, recorded_at)| *recorded_at)
                .map(|(key, _)| key.clone());
            match oldest_key {
                Some(evict) => {
                    guard.remove(&evict);
                }
                None => break,
            }
        }
    }

    /// Drops recorded compacted turns older than [`COMPACTED_TURNS_RETENTION_MS`] at `now_ms`.
    /// Returns the number of pruned entries.
    pub fn prune_compacted_turns(&self, now_ms: i64) -> usize {
        let mut guard = self.compacted_turns.lock();
        let before = guard.len();
        guard.retain(|_, recorded_at| {
            now_ms.saturating_sub(*recorded_at) < COMPACTED_TURNS_RETENTION_MS
        });
        before.saturating_sub(guard.len())
    }

    pub fn status(
        &self,
        policy: &BackgroundPolicy,
        inhibitor: &SleepInhibitor,
    ) -> SystemBackgroundStatus {
        let power = *self.power.lock();
        // Copy each mutex-protected field before building the struct: temporary guards inside a
        // struct literal live until the end of the expression, so locking `paused_reasons` twice
        // inline self-deadlocks the caller's Tokio worker thread.
        let pause_reasons = self.paused_reasons.lock().clone();
        let last_git_fetch_at_ms = *self.last_fetch_ms.lock();
        SystemBackgroundStatus {
            paused: !pause_reasons.is_empty(),
            pause_reasons,
            on_battery: power.on_battery,
            low_power: power.low_power,
            locked: power.locked,
            keeping_awake: inhibitor.is_holding(),
            git_fetch_interval_ms: duration_ms(policy.git_fetch_interval),
            provider_health_interval_ms: duration_ms(policy.provider_health_interval),
            last_git_fetch_at_ms,
        }
    }
}

fn duration_ms(duration: Duration) -> i64 {
    match i64::try_from(duration.as_millis()) {
        Ok(ms) => ms,
        Err(_) => i64::MAX,
    }
}

/// Reloads UI settings into the in-memory cache and applies "Keep awake while agents work".
pub async fn apply_ui_settings(state: &Arc<DaemonState>) {
    state.background.invalidate_ui_settings();
    let view = state.background.ui_settings(&state.store).await;
    state
        .sleep_inhibitor
        .set_enabled(view.bool("keepAwakeWhileAgentsWork", true));
}

/// Runs the power monitor and the periodic `git fetch` until shutdown.
pub fn spawn_background_loops(state: Arc<DaemonState>) {
    let monitor = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            if monitor.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            let policy = monitor
                .background
                .ui_settings(&monitor.store)
                .await
                .background_policy();
            let power = read_power_state_for_policy(&policy).await;
            *monitor.background.power.lock() = power;
            *monitor.background.paused_reasons.lock() = pause_reasons(&policy, &power);
            let interval = if monitor.agent_manager.active_turn_count() > 0 {
                policy.power_monitor_active_interval
            } else {
                policy.power_monitor_idle_interval
            };
            tokio::time::sleep(interval.max(MIN_POWER_MONITOR_INTERVAL)).await;
        }
    });
    tokio::spawn(async move {
        loop {
            let policy = state
                .background
                .ui_settings(&state.store)
                .await
                .background_policy();
            let wait = if policy.git_fetch_interval.is_zero() {
                Duration::from_secs(60)
            } else {
                policy.git_fetch_interval.max(MIN_GIT_FETCH_INTERVAL)
            };
            tokio::time::sleep(wait).await;
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if policy.git_fetch_interval.is_zero()
                || !state.background.paused_reasons.lock().is_empty()
            {
                continue;
            }
            fetch_watched_repositories(&state).await;
        }
    });
}

/// `git fetch` once per repository behind the folders connected clients currently watch.
/// Skips completely when no client is watching any workspace, and pauses watchers across each
/// repository's worktrees during fetch so `.git/refs` churn coalesces into a single refresh.
async fn fetch_watched_repositories(state: &Arc<DaemonState>) {
    let watched_keys = state.workspace_watcher.watched_keys();
    if watched_keys.is_empty() {
        return;
    }
    let env = state.env_resolver.current_env();
    // Group watched worktrees by repo root so we fetch each repository once and pause all of its
    // watched worktrees (including linked worktrees) while `.git/refs` updates.
    let mut repos: BTreeMap<PathBuf, (Vec<PathBuf>, bool)> = BTreeMap::new();
    for key in watched_keys {
        let key_path = PathBuf::from(&key);
        if let Ok(meta) = state.git_runner.repo_metadata(&key_path, &env).await {
            let entry = repos
                .entry(meta.toplevel)
                .or_insert_with(|| (Vec::new(), false));
            entry.0.push(key_path);
            if meta.origin_remote_url.is_some() {
                entry.1 = true;
            }
        }
    }
    if repos.is_empty() {
        return;
    }
    for (root, (watched_paths, has_origin_remote)) in repos {
        let has_remote = if has_origin_remote {
            true
        } else {
            state
                .git_runner
                .run(
                    &root,
                    &env,
                    &["remote"],
                    true,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .is_ok_and(|out| out.success && !out.stdout_lossy().trim().is_empty())
        };
        if !has_remote {
            continue;
        }
        let mut pause_guards = Vec::with_capacity(watched_paths.len().saturating_add(1));
        pause_guards.push(state.workspace_watcher.pause(&root));
        for wt_path in &watched_paths {
            pause_guards.push(state.workspace_watcher.pause(wt_path));
        }
        if let Err(err) = state
            .git_runner
            .run(
                &root,
                &env,
                &["fetch", "--quiet", "--prune", "--no-recurse-submodules"],
                true,
                Duration::from_secs(120),
                None,
            )
            .await
        {
            warn!(root = %root.display(), error = %err, "background git fetch failed");
        }
        drop(pause_guards);
    }
    *state.background.last_fetch_ms.lock() = Some(crate::now_ms());
}

/// Threads whose turn was still running: the ones a crash left behind (read before startup
/// reconciliation interrupts them) plus the ones recorded at the last clean shutdown.
pub async fn threads_to_continue(store: &CoreStore) -> Vec<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    if let Ok(threads) = store.list_threads(None, false).await {
        for thread in threads {
            if thread.latest_turn_status == Some(TurnStatus::Running)
                || thread.status == ThreadStatus::Running
                || thread.status == ThreadStatus::WaitingApproval
            {
                ids.insert(thread.id);
            }
        }
    }
    if let Ok(Some(Value::Array(saved))) = store.get_setting_value(CONTINUE_AFTER_RESTART_KEY).await
    {
        for id in saved.iter().filter_map(Value::as_str) {
            ids.insert(id.to_string());
        }
    }
    let _ = store
        .set_setting_value(CONTINUE_AFTER_RESTART_KEY, None)
        .await;
    ids.into_iter().collect()
}

/// Records the threads that are working, before a clean shutdown interrupts them.
pub async fn record_threads_to_continue(store: &CoreStore) {
    let Ok(threads) = store.list_threads(None, false).await else {
        return;
    };
    let ids: Vec<Value> = threads
        .into_iter()
        .filter(|thread| {
            thread.status == ThreadStatus::Running || thread.status == ThreadStatus::WaitingApproval
        })
        .map(|thread| Value::String(thread.id))
        .collect();
    if ids.is_empty() {
        return;
    }
    if let Err(err) = store
        .set_setting_value(CONTINUE_AFTER_RESTART_KEY, Some(&Value::Array(ids)))
        .await
    {
        warn!(error = %err, "could not record threads to continue after restart");
    }
}

/// Sends each interrupted thread a continuation message, when "Continue threads after
/// restarts" is on (default).
pub fn spawn_restart_continuation(state: Arc<DaemonState>, thread_ids: Vec<String>) {
    if thread_ids.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let view = state.background.ui_settings(&state.store).await;
        if !view.bool("continueThreadsAfterServerUpdate", true) {
            return;
        }
        // Let clients reconnect first so they see the continuation arrive.
        tokio::time::sleep(Duration::from_secs(3)).await;
        for thread_id in thread_ids {
            let Ok(thread) = state.store.get_thread(&thread_id).await else {
                continue;
            };
            if thread.archived {
                continue;
            }
            match state
                .agent_manager
                .send_turn(
                    &thread_id,
                    RESTART_CONTINUATION_PROMPT.to_string(),
                    Vec::new(),
                    None,
                    Vec::new(),
                    None,
                    None,
                    None,
                )
                .await
            {
                Ok(_) => info!(thread_id = %thread_id, "continued thread after restart"),
                Err(err) => {
                    warn!(thread_id = %thread_id, error = %err, "could not continue thread after restart")
                }
            }
        }
    });
}

/// Claude only compacts threads whose context holds at least this many tokens
/// (`COMPACTION_SUGGESTION_MIN_TOKENS` in the UI).
const IDLE_COMPACTION_MIN_TOKENS: i64 = 200_000;
/// Claude Code's prompt cache lives an hour from the last request.
const CLAUDE_PROMPT_CACHE_TTL_MS: i64 = 60 * 60_000;
/// How long before the cache expires "Before the cache expires" compacts. Compacting while the
/// cache is still warm reads the context at the cached price.
const IDLE_COMPACTION_LEAD_MS: i64 = 5 * 60_000;
/// What the compaction turn sends, as the UI's `/compact`.
pub const IDLE_COMPACTION_PROMPT: &str = "/compact";

/// The idle compaction mode for a provider instance: its own override unless that is
/// `default`, else the environment-wide one (`resolveIdleCompaction` in the UI).
pub fn resolve_idle_compaction(view: &UiSettingsView, instance_id: &str) -> String {
    let instance = view
        .value("providerInstances")
        .and_then(|instances| instances.get(instance_id))
        .and_then(|instance| instance.get("config"))
        .and_then(|config| config.get("idleCompaction"))
        .and_then(Value::as_str);
    if let Some(mode) = instance
        && mode != "default"
    {
        return mode.to_string();
    }
    if let Some(mode) = view.value("idleCompaction").and_then(Value::as_str) {
        return mode.to_string();
    }
    match view.value("compactIdleThreads") {
        Some(Value::String(mode)) => mode.clone(),
        Some(Value::Bool(true)) => "beforeCacheExpires".to_string(),
        _ => "onReturn".to_string(),
    }
}

/// Whether an idle Claude thread is due its "Before the cache expires" compaction: it is over
/// the token floor and inside the last few minutes of its prompt cache. Past expiry the cache
/// is already gone, so compacting then would cost as much as compacting on return.
pub fn is_idle_compaction_due(
    context_used_tokens: Option<i64>,
    last_activity_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    let (Some(tokens), Some(last_activity_ms)) = (context_used_tokens, last_activity_ms) else {
        return false;
    };
    let idle_ms = now_ms - last_activity_ms;
    tokens >= IDLE_COMPACTION_MIN_TOKENS
        && (CLAUDE_PROMPT_CACHE_TTL_MS - IDLE_COMPACTION_LEAD_MS..CLAUDE_PROMPT_CACHE_TTL_MS)
            .contains(&idle_ms)
}

/// The UI provider instance of a Claude thread, or `None` for other agents, which would get
/// `/compact` as a plain prompt. The built-in native `claude-code` agent is the default
/// `claudeAgent` instance; other agents keep their id as the instance id
/// (`instanceIdForAgentId` in the adapter).
pub fn claude_instance_id(
    provider: kingscode_protocol::ProviderKind,
    agent_id: &str,
) -> Option<&str> {
    if agent_id == "claude-code" {
        return Some("claudeAgent");
    }
    if provider == kingscode_protocol::ProviderKind::ClaudeCode || agent_id == "claude-agent-acp" {
        return Some(agent_id);
    }
    agent_id.starts_with("claudeAgent_").then_some(agent_id)
}

/// Checks idle Claude threads every minute and sends `/compact` to the ones whose prompt cache
/// is about to expire, when their idle compaction mode is "Before the cache expires".
pub fn spawn_idle_compaction_loop(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if state.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if !state.background.paused_reasons.lock().is_empty() {
                continue;
            }
            compact_idle_threads(&state).await;
        }
    });
}

async fn compact_idle_threads(state: &Arc<DaemonState>) {
    let view = state.background.ui_settings(&state.store).await;
    let Ok(threads) = state.store.list_threads(None, false).await else {
        return;
    };
    let now_ms = crate::now_ms();
    state.background.prune_compacted_turns(now_ms);
    for thread in threads {
        let Some(instance_id) = claude_instance_id(thread.provider, &thread.provider_agent_id)
        else {
            continue;
        };
        if thread.archived
            || thread.status != ThreadStatus::Idle
            || thread.latest_turn_status != Some(TurnStatus::Completed)
            || resolve_idle_compaction(&view, instance_id) != "beforeCacheExpires"
        {
            continue;
        }
        let Some(turn_id) = thread.latest_turn_id.clone() else {
            continue;
        };
        if state.background.is_turn_compacted(&turn_id) {
            continue;
        }
        let Ok(Some(turn)) = state.store.get_turn(&turn_id).await else {
            continue;
        };
        if !is_idle_compaction_due(turn.context_used_tokens, turn.finished_at_ms, now_ms) {
            continue;
        }
        state.background.record_compacted_turn(turn_id, now_ms);
        match state
            .agent_manager
            .send_turn(
                &thread.id,
                IDLE_COMPACTION_PROMPT.to_string(),
                Vec::new(),
                None,
                Vec::new(),
                None,
                None,
                // Marks the message so the UI labels it "Auto-compacted before cache expiry".
                Some(serde_json::json!({ "idleCompaction": "beforeCacheExpires" })),
            )
            .await
        {
            Ok(compaction) => {
                // The compaction's own turn must not trigger another one an hour later.
                state
                    .background
                    .record_compacted_turn(compaction.id, now_ms);
                info!(thread_id = %thread.id, "compacted idle thread before its cache expired");
            }
            Err(err) => {
                warn!(thread_id = %thread.id, error = %err, "could not compact idle thread")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn idle_compaction_is_due_only_in_the_last_minutes_of_the_cache() {
        let finished = 1_000_000_000;
        let at = |minutes: i64| finished + minutes * 60_000;
        assert!(!is_idle_compaction_due(
            Some(250_000),
            Some(finished),
            at(54)
        ));
        assert!(is_idle_compaction_due(
            Some(250_000),
            Some(finished),
            at(55)
        ));
        assert!(is_idle_compaction_due(
            Some(250_000),
            Some(finished),
            at(59)
        ));
        assert!(!is_idle_compaction_due(
            Some(250_000),
            Some(finished),
            at(60)
        ));
        assert!(!is_idle_compaction_due(
            Some(150_000),
            Some(finished),
            at(56)
        ));
        assert!(!is_idle_compaction_due(None, Some(finished), at(56)));
        assert!(!is_idle_compaction_due(Some(250_000), None, at(56)));
    }

    #[test]
    fn maps_claude_threads_to_their_instance() {
        use kingscode_protocol::ProviderKind;
        assert_eq!(
            claude_instance_id(ProviderKind::ClaudeCode, "claude-code"),
            Some("claudeAgent")
        );
        assert_eq!(
            claude_instance_id(ProviderKind::Acp, "claude-agent-acp"),
            Some("claude-agent-acp")
        );
        assert_eq!(
            claude_instance_id(ProviderKind::Acp, "claudeAgent_work"),
            Some("claudeAgent_work")
        );
        assert_eq!(claude_instance_id(ProviderKind::Acp, "codex-acp"), None);
    }

    #[test]
    fn resolves_idle_compaction_like_the_ui() {
        assert_eq!(
            resolve_idle_compaction(&UiSettingsView::new(None), "claude-code"),
            "onReturn"
        );
        let legacy = UiSettingsView::new(Some(json!({ "compactIdleThreads": true })));
        assert_eq!(
            resolve_idle_compaction(&legacy, "claude-code"),
            "beforeCacheExpires"
        );
        let view = UiSettingsView::new(Some(json!({
            "idleCompaction": "beforeCacheExpires",
            "compactIdleThreads": false,
            "providerInstances": {
                "claude-code": { "config": { "idleCompaction": "default" } },
                "claude-work": { "config": { "idleCompaction": "off" } }
            }
        })));
        assert_eq!(
            resolve_idle_compaction(&view, "claude-code"),
            "beforeCacheExpires"
        );
        assert_eq!(resolve_idle_compaction(&view, "claude-work"), "off");
    }

    #[test]
    fn resolves_profiles_and_custom_overrides() {
        assert_eq!(
            UiSettingsView::new(None).background_policy(),
            BackgroundPolicy::preset("balanced")
        );
        let custom = UiSettingsView::new(Some(json!({
            "backgroundActivity": {
                "profile": "custom",
                "baseProfile": "battery-saver",
                "overrides": { "automaticGitFetchInterval": 45000, "pauseWhenOnBattery": false }
            }
        })));
        let policy = custom.background_policy();
        assert_eq!(policy.git_fetch_interval, Duration::from_secs(45));
        assert!(!policy.pause_when_on_battery);
        assert!(policy.pause_when_host_low_power);
        assert_eq!(
            policy.provider_health_interval,
            Duration::from_secs(15 * 60)
        );
        // Overrides apply only to the custom profile.
        let preset = UiSettingsView::new(Some(json!({
            "backgroundActivity": { "profile": "performance", "overrides": { "automaticGitFetchInterval": 1 } }
        })));
        assert_eq!(
            preset.background_policy().git_fetch_interval,
            Duration::from_secs(60)
        );
        // Default balanced preset fetches every 3 minutes and polls power at >= 60s.
        let balanced = BackgroundPolicy::preset("balanced");
        assert_eq!(balanced.git_fetch_interval, Duration::from_secs(180));
        assert!(balanced.power_monitor_active_interval >= MIN_POWER_MONITOR_INTERVAL);
    }

    #[test]
    fn reads_macos_power_state() {
        let state = parse_macos_power(
            "Now drawing from 'Battery Power'\n -InternalBattery-0 80%",
            " lowpowermode         1\n",
            "\"IOConsoleUsers\" = ({\"CGSSessionScreenIsLocked\"=Yes})",
        );
        assert_eq!(
            state,
            PowerState {
                on_battery: true,
                low_power: true,
                locked: true
            }
        );
        let policy = BackgroundPolicy::preset("balanced");
        assert_eq!(pause_reasons(&policy, &state), vec!["low_power", "locked"]);
        assert_eq!(
            parse_macos_power("Now drawing from 'AC Power'", "", ""),
            PowerState::default()
        );
    }

    #[test]
    fn reads_bool_settings_with_defaults() {
        let view = UiSettingsView::new(Some(json!({ "keepAwakeWhileAgentsWork": false })));
        assert!(!view.bool("keepAwakeWhileAgentsWork", true));
        assert!(view.bool("continueThreadsAfterServerUpdate", true));
    }

    #[test]
    fn status_snapshot_reads_state_without_deadlocking() {
        let state = BackgroundState::default();
        let policy = BackgroundPolicy::preset("balanced");
        let inhibitor = SleepInhibitor::new();

        let initial = state.status(&policy, &inhibitor);
        assert!(!initial.paused);
        assert!(initial.pause_reasons.is_empty());
        assert_eq!(initial.last_git_fetch_at_ms, None);

        *state.power.lock() = PowerState {
            on_battery: true,
            low_power: true,
            locked: false,
        };
        *state.paused_reasons.lock() = vec!["low_power".to_string()];
        *state.last_fetch_ms.lock() = Some(1_700_000_000_000);

        let updated = state.status(&policy, &inhibitor);
        assert!(updated.paused);
        assert_eq!(updated.pause_reasons, vec!["low_power"]);
        assert!(updated.on_battery);
        assert!(updated.low_power);
        assert!(!updated.locked);
        assert_eq!(updated.last_git_fetch_at_ms, Some(1_700_000_000_000));
    }

    #[tokio::test]
    async fn ui_settings_cache_avoids_sqlite_reload_until_invalidated() {
        let dir = match tempfile::tempdir() {
            Ok(d) => d,
            Err(err) => panic!("tempdir: {err}"),
        };
        let db = match kingscode_core::CoreDb::open(dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("open db: {err}"),
        };
        let store = CoreStore::new(db);
        if let Err(err) = store
            .set_ui_settings(&json!({ "keepAwakeWhileAgentsWork": false }))
            .await
        {
            panic!("set initial settings: {err}");
        }

        let state = BackgroundState::default();
        let first = state.ui_settings(&store).await;
        assert!(!first.bool("keepAwakeWhileAgentsWork", true));

        // Direct DB update is NOT observed while the in-memory cache is warm.
        if let Err(err) = store
            .set_ui_settings(&json!({ "keepAwakeWhileAgentsWork": true }))
            .await
        {
            panic!("update settings: {err}");
        }
        let still_cached = state.ui_settings(&store).await;
        assert!(!still_cached.bool("keepAwakeWhileAgentsWork", true));

        // Invalidating the cache forces the next read to reload the updated settings from SQLite.
        state.invalidate_ui_settings();
        let reloaded = state.ui_settings(&store).await;
        assert!(reloaded.bool("keepAwakeWhileAgentsWork", false));

        store.db().close().await;
    }

    #[test]
    fn compacted_turns_prunes_by_ttl_and_enforces_size_cap() {
        let state = BackgroundState::default();
        let t0 = 1_000_000_000i64;
        state.record_compacted_turn_with_limit("turn-1".to_string(), t0, 2);
        state.record_compacted_turn_with_limit("turn-2".to_string(), t0 + 1_000, 2);
        assert!(state.is_turn_compacted("turn-1"));
        assert!(state.is_turn_compacted("turn-2"));

        // Recording a 3rd entry past the cap evicts the oldest (`turn-1`).
        state.record_compacted_turn_with_limit("turn-3".to_string(), t0 + 2_000, 2);
        assert!(!state.is_turn_compacted("turn-1"));
        assert!(state.is_turn_compacted("turn-2"));
        assert!(state.is_turn_compacted("turn-3"));

        // Entries older than COMPACTED_TURNS_RETENTION_MS are pruned.
        let after_turn_2 = t0 + 1_000 + COMPACTED_TURNS_RETENTION_MS;
        assert_eq!(state.prune_compacted_turns(after_turn_2), 1);
        assert!(!state.is_turn_compacted("turn-2"));
        assert!(state.is_turn_compacted("turn-3"));
    }

    #[tokio::test]
    async fn power_state_probe_short_circuits_when_all_pause_flags_disabled() {
        let policy = BackgroundPolicy {
            git_fetch_interval: Duration::from_secs(180),
            provider_health_interval: Duration::from_secs(300),
            power_monitor_active_interval: Duration::from_secs(60),
            power_monitor_idle_interval: Duration::from_secs(300),
            pause_when_host_locked: false,
            pause_when_host_low_power: false,
            pause_when_on_battery: false,
        };
        assert_eq!(
            read_power_state_for_policy(&policy).await,
            PowerState::default()
        );
    }

    #[tokio::test]
    async fn ui_settings_cache_generation_guard_prevents_stale_overwrite() {
        // Case 1: `invalidate_ui_settings()` during an in-flight cold load prevents stale cache fill.
        let state = Arc::new(BackgroundState::default());
        let load_started = Arc::new(tokio::sync::Notify::new());
        let load_release = Arc::new(tokio::sync::Notify::new());

        let reader = {
            let s = Arc::clone(&state);
            let started = Arc::clone(&load_started);
            let release = Arc::clone(&load_release);
            tokio::spawn(async move {
                s.ui_settings_with(|| async move {
                    started.notify_one();
                    release.notified().await;
                    UiSettingsView::new(Some(json!({ "keepAwakeWhileAgentsWork": false })))
                })
                .await
            })
        };

        load_started.notified().await;
        state.invalidate_ui_settings();
        load_release.notify_waiters();

        let returned = match tokio::time::timeout(Duration::from_secs(2), reader).await {
            Ok(Ok(view)) => view,
            other => panic!("unexpected reader join: {other:?}"),
        };
        assert!(!returned.bool("keepAwakeWhileAgentsWork", true));
        assert!(
            state.ui_settings_cache.lock().value.is_none(),
            "stale load must not repopulate cache after invalidation"
        );

        // Case 2: `set_cached_ui_settings()` during an in-flight cold load is preserved.
        let load_started_2 = Arc::new(tokio::sync::Notify::new());
        let load_release_2 = Arc::new(tokio::sync::Notify::new());
        let reader_2 = {
            let s = Arc::clone(&state);
            let started = Arc::clone(&load_started_2);
            let release = Arc::clone(&load_release_2);
            tokio::spawn(async move {
                s.ui_settings_with(|| async move {
                    started.notify_one();
                    release.notified().await;
                    UiSettingsView::new(Some(json!({ "keepAwakeWhileAgentsWork": false })))
                })
                .await
            })
        };

        load_started_2.notified().await;
        state.set_cached_ui_settings(UiSettingsView::new(Some(
            json!({ "keepAwakeWhileAgentsWork": true }),
        )));
        load_release_2.notify_waiters();

        let _ = match tokio::time::timeout(Duration::from_secs(2), reader_2).await {
            Ok(Ok(view)) => view,
            other => panic!("unexpected reader_2 join: {other:?}"),
        };
        let cached = match state.ui_settings_cache.lock().value.clone() {
            Some(v) => v,
            None => panic!("expected newer cached view to remain present"),
        };
        assert!(
            cached.bool("keepAwakeWhileAgentsWork", false),
            "stale load must not overwrite newer set_cached_ui_settings value"
        );
    }

    #[test]
    fn explicit_git_fetch_interval_override_of_ten_seconds_is_preserved() {
        assert_eq!(MIN_GIT_FETCH_INTERVAL, Duration::from_secs(5));
        let custom = UiSettingsView::new(Some(json!({
            "backgroundActivity": {
                "profile": "custom",
                "baseProfile": "balanced",
                "overrides": { "automaticGitFetchInterval": 10000 }
            }
        })));
        let policy = custom.background_policy();
        assert_eq!(policy.git_fetch_interval, Duration::from_secs(10));
        assert_eq!(
            policy.git_fetch_interval.max(MIN_GIT_FETCH_INTERVAL),
            Duration::from_secs(10)
        );
    }
}
