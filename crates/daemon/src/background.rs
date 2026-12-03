//! Background activity the daemon runs on its own (Settings → Maintenance): a sleep inhibitor
//! while agents work, periodic `git fetch` for open repositories, power-aware pausing, and
//! continuing threads a restart interrupted. Policies come from the UI's server settings blob
//! (`system.ui_settings_set`), read with the same defaults the UI applies.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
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

/// The UI's server settings, read with the UI's defaults.
#[derive(Debug, Clone, Default)]
pub struct UiSettingsView(Value);

/// A resolved background activity profile (`resolveBackgroundActivitySettings` in the UI).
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
    fn preset(profile: &str) -> Self {
        match profile {
            "performance" => Self {
                git_fetch_interval: Duration::from_secs(15),
                provider_health_interval: Duration::from_secs(60),
                power_monitor_active_interval: Duration::from_secs(30),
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
                git_fetch_interval: Duration::from_secs(30),
                provider_health_interval: Duration::from_secs(5 * 60),
                power_monitor_active_interval: Duration::from_secs(30),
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
    if cfg!(target_os = "macos") {
        let batt = command_stdout("pmset", &["-g", "batt"]).await;
        let settings = command_stdout("pmset", &["-g"]).await;
        let ioreg = command_stdout("ioreg", &["-n", "Root", "-d1"]).await;
        let text = |value: &Option<String>| match value {
            Some(text) => text.clone(),
            None => String::new(),
        };
        return parse_macos_power(&text(&batt), &text(&settings), &text(&ioreg));
    }
    if cfg!(target_os = "linux") {
        let mut state = PowerState::default();
        if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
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
        if let Some(profile) = command_stdout("powerprofilesctl", &["get"]).await {
            state.low_power = profile.trim() == "power-saver";
        }
        if let Ok(session) = std::env::var("XDG_SESSION_ID")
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

/// Latest background state, for `system.background_status`.
#[derive(Default)]
pub struct BackgroundState {
    pub power: Mutex<PowerState>,
    pub paused_reasons: Mutex<Vec<String>>,
    pub last_fetch_ms: Mutex<Option<i64>>,
    /// Turns idle compaction already answered, so each idle stretch compacts once.
    pub compacted_turns: Mutex<std::collections::HashSet<String>>,
}

impl BackgroundState {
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

/// Reads the UI settings and applies "Keep awake while agents work".
pub async fn apply_ui_settings(state: &Arc<DaemonState>) {
    let view = UiSettingsView::load(&state.store).await;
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
            let policy = UiSettingsView::load(&monitor.store)
                .await
                .background_policy();
            let power = read_power_state().await;
            *monitor.background.power.lock() = power;
            *monitor.background.paused_reasons.lock() = pause_reasons(&policy, &power);
            let interval = if monitor.agent_manager.active_turn_count() > 0 {
                policy.power_monitor_active_interval
            } else {
                policy.power_monitor_idle_interval
            };
            tokio::time::sleep(interval.max(Duration::from_secs(15))).await;
        }
    });
    tokio::spawn(async move {
        loop {
            let policy = UiSettingsView::load(&state.store).await.background_policy();
            let wait = if policy.git_fetch_interval.is_zero() {
                Duration::from_secs(60)
            } else {
                policy.git_fetch_interval.max(Duration::from_secs(5))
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

/// `git fetch` once per repository behind the folders the UI watches. The gitdir watcher then
/// reports new ahead/behind counts.
async fn fetch_watched_repositories(state: &Arc<DaemonState>) {
    let env = state.env_resolver.current_env();
    let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
    for key in state.workspace_watcher.watched_keys() {
        if let Ok(root) = state.git_runner.repo_root(Path::new(&key), &env).await {
            roots.insert(root);
        }
    }
    for root in roots {
        let has_remote = state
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
            .is_ok_and(|out| out.success && !out.stdout_lossy().trim().is_empty());
        if !has_remote {
            continue;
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
        let view = UiSettingsView::load(&state.store).await;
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
    let view = UiSettingsView::load(&state.store).await;
    let Ok(threads) = state.store.list_threads(None, false).await else {
        return;
    };
    let now_ms = crate::now_ms();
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
        if state.background.compacted_turns.lock().contains(&turn_id) {
            continue;
        }
        let Ok(Some(turn)) = state.store.get_turn(&turn_id).await else {
            continue;
        };
        if !is_idle_compaction_due(turn.context_used_tokens, turn.finished_at_ms, now_ms) {
            continue;
        }
        state.background.compacted_turns.lock().insert(turn_id);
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
                    .compacted_turns
                    .lock()
                    .insert(compaction.id);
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
            Duration::from_secs(15)
        );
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
}
