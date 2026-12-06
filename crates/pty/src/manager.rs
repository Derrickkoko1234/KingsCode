//! OS PTY session lifecycle, reader/writer threads, coalesced credit-paced
//! byte streaming, process-group reaping, and foreground subprocess detection.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kingscode_core::CoreStore;
use kingscode_env::EnvResolver;
use parking_lot::Mutex as ParkingMutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use sysinfo::{Pid, ProcessesToUpdate, System};
use thiserror::Error;
use tokio::sync::{Notify, broadcast, mpsc as tokio_mpsc};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::ring_buffer::{SCROLLBACK_CAPACITY_BYTES, ScrollbackRingBuffer};

/// Initial un-credited byte allowance per active PTY attachment (256 KiB).
pub const DEFAULT_INITIAL_CREDIT_BYTES: usize = 256 * 1024;
/// Bounded output queue capacity (in coalesced batches) for attached interactive subscribers.
/// Attached subscribers are credit-paced. When the channel is full the pump waits for the
/// consumer (the same backpressure the credit gate already applies) instead of dropping an
/// interactive terminal over a brief stall; a closed receiver ends the wait.
pub const ATTACHED_OUTPUT_CHANNEL_CAPACITY: usize = 256;
/// Maximum time the output pump waits for a stalled attached subscriber's bounded channel
/// before dropping that slow subscriber so other attached terminals stay responsive.
const ATTACHED_SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded output queue capacity (in coalesced batches) for read-only observers.
///
/// Overflow policy: the PTY protocol (`PtyLifecycleUpdate`) has no lagged/resync marker, so
/// when an observer's bounded channel fills up, `pump_pty_output` never blocks — it drops
/// that slow observer (removing its sender and closing its `output_rx`).
pub const OBSERVER_OUTPUT_CHANNEL_CAPACITY: usize = 64;
/// Idle TTL after which a running session with no subscribers is reaped (30 minutes).
pub const INACTIVE_SESSION_IDLE_TTL: Duration = Duration::from_secs(30 * 60);
/// Maximum number of inactive (unsubscribed) running sessions retained concurrently.
pub const MAX_INACTIVE_SESSIONS: usize = 32;
const READER_CHUNK_BYTES: usize = 8 * 1024;
const COALESCE_WINDOW: Duration = Duration::from_millis(10);
const MAX_COALESCED_BATCH_BYTES: usize = 32 * 1024;
const SUBPROCESS_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Window after the last write during which an unattached PTY is still polled for foreground
/// subprocess state changes.
const RECENT_WRITE_POLL_WINDOW: Duration = Duration::from_secs(10);

/// Errors returned by `PtyManager` operations.
#[derive(Debug, Error)]
pub enum PtyError {
    #[error("PTY session not found: {0}")]
    NotFound(String),
    #[error("invalid PTY request: {0}")]
    InvalidInput(String),
    #[error("working directory does not exist: {0}")]
    CwdNotFound(String),
    #[error("working directory is not a directory: {0}")]
    CwdNotDirectory(String),
    #[error("failed to spawn PTY session: {0}")]
    SpawnFailed(String),
    #[error("PTY I/O error: {0}")]
    Io(String),
    #[error("PTY manager is shutting down")]
    ShuttingDown,
}

/// Parameters required to spawn or resolve a PTY session.
#[derive(Debug, Clone)]
pub struct PtySessionConfig {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub env: BTreeMap<String, String>,
    pub label: Option<String>,
}

/// Coherent point-in-time snapshot of a PTY session.
#[derive(Debug, Clone)]
pub struct PtySnapshot {
    pub pty_id: String,
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub status: String,
    pub pid: Option<u32>,
    pub history: Vec<u8>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub label: String,
    pub updated_at_ms: i64,
    pub sequence: u64,
    pub cols: u16,
    pub rows: u16,
    pub has_running_subprocess: bool,
    pub error: Option<String>,
}

/// Lightweight terminal metadata summary.
#[derive(Debug, Clone)]
pub struct PtySummary {
    pub pty_id: String,
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub status: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub has_running_subprocess: bool,
    pub label: String,
    pub updated_at_ms: i64,
}

/// Out-of-band lifecycle update for a single PTY session.
#[derive(Debug, Clone)]
pub enum PtyLifecycleUpdate {
    Restarted {
        snapshot: PtySnapshot,
    },
    Cleared {
        pty_id: String,
        thread_id: String,
        terminal_id: String,
        sequence: u64,
    },
    Exited {
        pty_id: String,
        thread_id: String,
        terminal_id: String,
        sequence: u64,
        exit_code: Option<i32>,
        exit_signal: Option<i32>,
    },
    Closed {
        pty_id: String,
        thread_id: String,
        terminal_id: String,
        sequence: u64,
    },
    Activity {
        pty_id: String,
        thread_id: String,
        terminal_id: String,
        sequence: u64,
        has_running_subprocess: bool,
        label: String,
        cols: u16,
        rows: u16,
    },
    Error {
        pty_id: String,
        thread_id: String,
        terminal_id: String,
        sequence: u64,
        message: String,
    },
}

/// Workspace-wide PTY metadata broadcast item.
#[derive(Debug, Clone)]
pub enum PtyMetadataUpdate {
    Upsert(PtySummary),
    Remove {
        thread_id: String,
        terminal_id: String,
    },
}

/// Live subscription handle returned by `attach` or `observe`.
pub struct PtyAttachHandle {
    pub pty_id: String,
    pub snapshot: PtySnapshot,
    pub output_rx: tokio_mpsc::Receiver<Vec<u8>>,
    pub event_rx: broadcast::Receiver<PtyLifecycleUpdate>,
    pub subscriber_id: u64,
    pub is_attached: bool,
}

#[derive(Debug)]
struct CreditTracker {
    attached_subscribers: usize,
    available_credit: usize,
    closed: bool,
}

struct SessionMutable {
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    leader_pid: Option<u32>,
    pgid: Option<i32>,
    proc_record_id: Option<String>,
    cols: u16,
    rows: u16,
    status: String,
    exit_code: Option<i32>,
    exit_signal: Option<i32>,
    has_running_subprocess: bool,
    error: Option<String>,
    label: String,
    updated_at_ms: i64,
    last_active_at: Instant,
    last_written_at: Option<Instant>,
    sequence: u64,
    scrollback: ScrollbackRingBuffer,
    writer_tx: Option<mpsc::SyncSender<Vec<u8>>>,
    attached: HashMap<u64, tokio_mpsc::Sender<Vec<u8>>>,
    observers: HashMap<u64, tokio_mpsc::Sender<Vec<u8>>>,
    /// The shell's kill-on-close job; see `assign_kill_on_close_job`. Dropping it stops the
    /// shell and everything it started.
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

struct PtySession {
    id: String,
    thread_id: String,
    terminal_id: String,
    cwd: String,
    worktree_path: Option<String>,
    initial_credit_bytes: usize,
    credit: Arc<(Mutex<CreditTracker>, Condvar)>,
    mutable: ParkingMutex<SessionMutable>,
    event_tx: broadcast::Sender<PtyLifecycleUpdate>,
}

/// Coordinates active PTY sessions across threads and WebSocket connections.
pub struct PtyManager {
    store: CoreStore,
    env_resolver: Arc<EnvResolver>,
    sessions: RwLock<HashMap<String, Arc<PtySession>>>,
    by_key: RwLock<HashMap<(String, String), String>>,
    metadata_tx: broadcast::Sender<PtyMetadataUpdate>,
    next_sub_id: AtomicU64,
    shutting_down: AtomicBool,
    poller_started: AtomicBool,
    poller_notify: Arc<Notify>,
    initial_credit_bytes: usize,
    inactive_session_idle_ttl: Duration,
    max_inactive_sessions: usize,
}

impl Drop for PtyManager {
    fn drop(&mut self) {
        self.poller_notify.notify_one();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionReapCandidate {
    pty_id: String,
    is_running: bool,
    has_subscribers: bool,
    last_active_at: Instant,
}

/// Selects session IDs that should be reaped:
/// 1. Exited sessions with no active subscribers.
/// 2. Inactive (unsubscribed) running sessions idle for at least `idle_ttl`.
/// 3. Excess inactive (unsubscribed) running sessions beyond `max_inactive` (LRU first).
fn select_sessions_to_reap(
    candidates: &[SessionReapCandidate],
    now: Instant,
    idle_ttl: Duration,
    max_inactive: usize,
) -> Vec<String> {
    let mut to_reap = Vec::new();
    let mut surviving_inactive: Vec<&SessionReapCandidate> = Vec::new();

    for candidate in candidates {
        if candidate.has_subscribers {
            continue;
        }
        if !candidate.is_running {
            to_reap.push(candidate.pty_id.clone());
            continue;
        }
        if now.saturating_duration_since(candidate.last_active_at) >= idle_ttl {
            to_reap.push(candidate.pty_id.clone());
        } else {
            surviving_inactive.push(candidate);
        }
    }

    if surviving_inactive.len() > max_inactive {
        surviving_inactive.sort_by(|a, b| {
            a.last_active_at
                .cmp(&b.last_active_at)
                .then_with(|| a.pty_id.cmp(&b.pty_id))
        });
        let excess = surviving_inactive.len().saturating_sub(max_inactive);
        for candidate in surviving_inactive.into_iter().take(excess) {
            to_reap.push(candidate.pty_id.clone());
        }
    }

    to_reap
}

/// Returns whether a session should be checked on the shared foreground-subprocess poller tick.
fn should_poll_subprocess(
    is_running: bool,
    has_subscribers: bool,
    last_written_at: Option<Instant>,
    now: Instant,
    recent_write_window: Duration,
) -> bool {
    if !is_running {
        return false;
    }
    if has_subscribers {
        return true;
    }
    match last_written_at {
        Some(written_at) => now.saturating_duration_since(written_at) < recent_write_window,
        None => false,
    }
}

/// Sends a coalesced output batch to bounded subscriber channels without blocking.
///
/// Returns subscriber IDs whose channel is full or closed so the caller can drop them
/// outside the hot send loop.
fn fanout_output_batch(senders: &[(u64, tokio_mpsc::Sender<Vec<u8>>)], batch: &[u8]) -> Vec<u64> {
    let mut dropped = Vec::new();
    for (subscriber_id, tx) in senders {
        match tx.try_send(batch.to_vec()) {
            Ok(()) => {}
            Err(tokio_mpsc::error::TrySendError::Full(_)) => {
                debug!(
                    subscriber_id,
                    "dropping slow PTY subscriber whose bounded output channel is full"
                );
                dropped.push(*subscriber_id);
            }
            Err(tokio_mpsc::error::TrySendError::Closed(_)) => {
                dropped.push(*subscriber_id);
            }
        }
    }
    dropped
}

struct PendingAttachedSend<'a> {
    id: u64,
    tx: &'a tokio_mpsc::Sender<Vec<u8>>,
    payload: Vec<u8>,
}

/// Sends a coalesced output batch to attached (credit-paced) subscribers without letting a
/// stalled subscriber block healthy peers, waiting up to `timeout` before dropping stalled
/// channels. Must run on the pump's OS thread, never inside an async context.
///
/// Returns subscriber IDs whose receiver closed or stayed full past `timeout`.
fn send_output_batch_to_attached_with_timeout(
    senders: &[(u64, tokio_mpsc::Sender<Vec<u8>>)],
    batch: &[u8],
    timeout: Duration,
    is_closed: &mut dyn FnMut() -> bool,
) -> Vec<u64> {
    let mut dropped = Vec::new();
    let mut pending: Vec<PendingAttachedSend<'_>> = Vec::new();

    // Pass 1: deliver immediately to every non-full channel so healthy subscribers never stall.
    for (subscriber_id, tx) in senders {
        match tx.try_send(batch.to_vec()) {
            Ok(()) => {}
            Err(tokio_mpsc::error::TrySendError::Closed(_)) => {
                dropped.push(*subscriber_id);
            }
            Err(tokio_mpsc::error::TrySendError::Full(payload)) => {
                pending.push(PendingAttachedSend {
                    id: *subscriber_id,
                    tx,
                    payload,
                });
            }
        }
    }

    if pending.is_empty() {
        return dropped;
    }

    // Pass 2: bounded backoff wait only for subscribers whose channel was full.
    let deadline = Instant::now() + timeout;
    let mut sleep_dur = Duration::from_millis(1);
    let max_sleep = Duration::from_millis(10);

    while !pending.is_empty() {
        if is_closed() {
            break;
        }
        let mut still_pending = Vec::new();
        for item in pending.drain(..) {
            match item.tx.try_send(item.payload) {
                Ok(()) => {}
                Err(tokio_mpsc::error::TrySendError::Closed(_)) => {
                    dropped.push(item.id);
                }
                Err(tokio_mpsc::error::TrySendError::Full(payload)) => {
                    still_pending.push(PendingAttachedSend {
                        id: item.id,
                        tx: item.tx,
                        payload,
                    });
                }
            }
        }
        if still_pending.is_empty() {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            for item in still_pending {
                debug!(
                    subscriber_id = item.id,
                    "dropping stalled PTY attached subscriber after send timeout"
                );
                dropped.push(item.id);
            }
            break;
        }
        pending = still_pending;
        std::thread::sleep(sleep_dur.min(remaining));
        sleep_dur = (sleep_dur * 2).min(max_sleep);
    }

    dropped
}

/// Sends a coalesced output batch to attached (credit-paced) subscribers, waiting up to
/// [`ATTACHED_SEND_TIMEOUT`] while a channel is full. Must run on the pump's OS thread,
/// never inside an async context.
///
/// Returns subscriber IDs whose receiver has closed or timed out.
#[cfg(test)]
fn send_output_batch_to_attached(
    senders: &[(u64, tokio_mpsc::Sender<Vec<u8>>)],
    batch: &[u8],
) -> Vec<u64> {
    send_output_batch_to_attached_with_timeout(senders, batch, ATTACHED_SEND_TIMEOUT, &mut || false)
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

fn clamp_cols(cols: u16) -> u16 {
    if cols == 0 { 80 } else { cols.clamp(1, 1000) }
}

fn clamp_rows(rows: u16) -> u16 {
    if rows == 0 { 24 } else { rows.clamp(1, 500) }
}

fn sanitize_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Picks the shell for an interactive terminal. `$SHELL` wins on Unix; the fallback is `zsh` on
/// macOS and `bash` (then `sh`) elsewhere.
#[cfg(not(windows))]
fn default_shell() -> String {
    match std::env::var("SHELL") {
        Ok(val) if !val.trim().is_empty() => return val,
        _ => {}
    }
    if cfg!(target_os = "macos") {
        return "/bin/zsh".to_string();
    }
    if Path::new("/bin/bash").is_file() {
        "/bin/bash".to_string()
    } else {
        "/bin/sh".to_string()
    }
}

/// Picks the shell for an interactive terminal on Windows: Windows PowerShell when it is
/// installed, otherwise `%COMSPEC%` (`cmd.exe`). `$SHELL` is ignored because a POSIX path in it
/// cannot be launched natively.
#[cfg(windows)]
fn default_shell() -> String {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let powershell = Path::new(&root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if powershell.is_file() {
            return powershell.to_string_lossy().into_owned();
        }
    }
    match std::env::var("COMSPEC") {
        Ok(val) if !val.trim().is_empty() => val,
        _ => "cmd.exe".to_string(),
    }
}

fn lookup_process_start_time(pid: u32) -> i64 {
    let mut sys = System::new();
    let sys_pid = Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
    match sys.process(sys_pid) {
        Some(proc_info) => match i64::try_from(proc_info.start_time()) {
            Ok(t) => t,
            Err(_) => 0,
        },
        None => 0,
    }
}

/// Windows has no process groups, so a terminal's shell runs in a Job Object that terminates
/// every process in it when its last handle closes. What the shell starts afterwards (a dev
/// server, `npm` and the `node` behind it) joins the job automatically, so closing the job
/// stops the whole tree: when the session closes it, or when KingsCode dies, since Windows
/// closes a dead process's handles. Call it right after spawning, before the shell runs
/// anything.
///
/// Trade-off: GUI apps the shell launches (`start notepad`, `explorer .`, a browser that
/// `vite --open` starts when none is running) join the job too, so they close with the
/// terminal, unlike on macOS and Linux. While one is open the terminal also counts as
/// running a subprocess. Stopping orphaned dev servers and watchers is the more common need,
/// so this is the default.
///
/// Returns `None` (after logging) when the job cannot be created or the shell cannot join it.
#[cfg(windows)]
fn assign_kill_on_close_job(child: &(dyn Child + Send + Sync)) -> Option<win32job::Job> {
    let Some(handle) = child.as_raw_handle() else {
        return None;
    };
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = match win32job::Job::create_with_limit_info(&info) {
        Ok(job) => job,
        Err(err) => {
            warn!(error = %err, "failed to create terminal job object");
            return None;
        }
    };
    match job.assign_process(handle as isize) {
        Ok(()) => Some(job),
        Err(err) => {
            warn!(error = %err, "failed to add terminal shell to its job object");
            None
        }
    }
}

/// Whether anything besides the shell runs in the terminal's job: the Windows stand-in for
/// "the foreground process group is not the shell's".
#[cfg(windows)]
fn job_runs_more_than_the_shell(job: &win32job::Job) -> bool {
    match job.query_process_id_list() {
        Ok(pids) => pids.len() > 1,
        Err(_) => false,
    }
}

#[cfg(windows)]
fn detect_foreground_subprocess(mutable: &SessionMutable) -> bool {
    mutable
        .job
        .as_ref()
        .is_some_and(job_runs_more_than_the_shell)
}

#[cfg(not(windows))]
fn detect_foreground_subprocess(mutable: &SessionMutable) -> bool {
    let Some(master) = mutable.master.as_ref() else {
        return false;
    };
    // portable_pty reports the foreground process group on unix only; Windows has none.
    #[cfg(unix)]
    let foreground_group = master.process_group_leader();
    #[cfg(not(unix))]
    let foreground_group: Option<i32> = {
        let _ = master;
        None
    };
    let Some(fg_pgid) = foreground_group else {
        return false;
    };
    let Some(leader) = mutable.leader_pid else {
        return false;
    };
    let Ok(leader_i32) = i32::try_from(leader) else {
        return false;
    };
    fg_pgid > 0 && fg_pgid != leader_i32
}

fn snapshot_from_session(
    session: &PtySession,
    mutable: &SessionMutable,
    max_history_bytes: Option<usize>,
) -> PtySnapshot {
    let history = match max_history_bytes {
        Some(limit) => mutable.scrollback.snapshot_with_max_bytes(limit),
        None => mutable.scrollback.snapshot_bytes(),
    };
    PtySnapshot {
        pty_id: session.id.clone(),
        thread_id: session.thread_id.clone(),
        terminal_id: session.terminal_id.clone(),
        cwd: session.cwd.clone(),
        worktree_path: session.worktree_path.clone(),
        status: mutable.status.clone(),
        pid: mutable.leader_pid,
        history,
        exit_code: mutable.exit_code,
        exit_signal: mutable.exit_signal,
        label: mutable.label.clone(),
        updated_at_ms: mutable.updated_at_ms,
        sequence: mutable.sequence,
        cols: mutable.cols,
        rows: mutable.rows,
        has_running_subprocess: detect_foreground_subprocess(mutable),
        error: mutable.error.clone(),
    }
}

fn summary_from_session(session: &PtySession, mutable: &SessionMutable) -> PtySummary {
    PtySummary {
        pty_id: session.id.clone(),
        thread_id: session.thread_id.clone(),
        terminal_id: session.terminal_id.clone(),
        cwd: session.cwd.clone(),
        worktree_path: session.worktree_path.clone(),
        status: mutable.status.clone(),
        pid: mutable.leader_pid,
        exit_code: mutable.exit_code,
        exit_signal: mutable.exit_signal,
        has_running_subprocess: detect_foreground_subprocess(mutable),
        label: mutable.label.clone(),
        updated_at_ms: mutable.updated_at_ms,
    }
}

fn kill_session_process_group(pgid: Option<i32>, child: Option<&mut Box<dyn Child + Send + Sync>>) {
    #[cfg(unix)]
    if let Some(pgid_val) = pgid
        && pgid_val > 0
    {
        let target = nix::unistd::Pid::from_raw(pgid_val);
        let _ = nix::sys::signal::killpg(target, nix::sys::signal::Signal::SIGTERM);
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            if nix::sys::signal::killpg(target, None).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = nix::sys::signal::killpg(target, nix::sys::signal::Signal::SIGKILL);
    }

    #[cfg(not(unix))]
    let _ = pgid;

    if let Some(ch) = child {
        let _ = ch.kill();
    }
}

impl PtyManager {
    /// Creates a new `PtyManager` with the default 256 KiB credit window.
    pub fn new(store: CoreStore, env_resolver: Arc<EnvResolver>) -> Arc<Self> {
        Self::with_initial_credit(store, env_resolver, DEFAULT_INITIAL_CREDIT_BYTES)
    }

    /// Creates a `PtyManager` with a custom credit allowance (useful for tests).
    pub fn with_initial_credit(
        store: CoreStore,
        env_resolver: Arc<EnvResolver>,
        initial_credit_bytes: usize,
    ) -> Arc<Self> {
        let (metadata_tx, _) = broadcast::channel(256);
        let manager = Arc::new(Self {
            store,
            env_resolver,
            sessions: RwLock::new(HashMap::new()),
            by_key: RwLock::new(HashMap::new()),
            metadata_tx,
            next_sub_id: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
            poller_started: AtomicBool::new(false),
            poller_notify: Arc::new(Notify::new()),
            initial_credit_bytes: initial_credit_bytes.max(64),
            inactive_session_idle_ttl: INACTIVE_SESSION_IDLE_TTL,
            max_inactive_sessions: MAX_INACTIVE_SESSIONS,
        });
        manager.ensure_shared_poller_started();
        manager
    }

    fn ensure_shared_poller_started(self: &Arc<Self>) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .poller_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let manager_weak = Arc::downgrade(self);
        let notify = Arc::clone(&self.poller_notify);
        handle.spawn(run_shared_poller(manager_weak, notify));
    }

    /// Broadcast receiver for workspace-wide PTY session add/update/remove events.
    pub fn subscribe_metadata(&self) -> broadcast::Receiver<PtyMetadataUpdate> {
        self.metadata_tx.subscribe()
    }

    /// Lists summaries for all tracked PTY sessions.
    pub fn list_summaries(&self) -> Vec<PtySummary> {
        let list: Vec<Arc<PtySession>> = match self.sessions.read() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(_) => Vec::new(),
        };
        list.into_iter()
            .map(|session| {
                let mutable = session.mutable.lock();
                summary_from_session(&session, &mutable)
            })
            .collect()
    }

    /// Opens a new PTY session for `(thread_id, terminal_id)` or returns the
    /// existing running session's snapshot.
    pub async fn open_or_get(
        self: &Arc<Self>,
        config: PtySessionConfig,
    ) -> Result<PtySnapshot, PtyError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(PtyError::ShuttingDown);
        }
        let existing = self.find_session(&config.thread_id, &config.terminal_id);
        if let Some(session) = existing {
            let existing_snap = {
                let mut mutable = session.mutable.lock();
                if mutable.status == "running" {
                    mutable.last_active_at = Instant::now();
                    Some(snapshot_from_session(&session, &mutable, None))
                } else {
                    None
                }
            };
            if let Some(snap) = existing_snap {
                return Ok(snap);
            }
            let _ = self.close_session_by_id(&session.id).await;
        }
        self.spawn_new_session(config).await
    }

    /// Attaches an interactive client stream to `(thread_id, terminal_id)`, opening
    /// a session automatically when `cwd` is provided or restarting a stopped one if asked.
    pub async fn attach(
        self: &Arc<Self>,
        config: PtySessionConfig,
        restart_if_not_running: bool,
        max_history_bytes: Option<usize>,
    ) -> Result<PtyAttachHandle, PtyError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(PtyError::ShuttingDown);
        }

        let maybe_existing = self.find_session(&config.thread_id, &config.terminal_id);
        let session = match maybe_existing {
            Some(existing) => {
                let is_running = {
                    let mutable = existing.mutable.lock();
                    mutable.status == "running"
                };
                if !is_running && restart_if_not_running && !config.cwd.trim().is_empty() {
                    let _ = self.close_session_by_id(&existing.id).await;
                    let snap = match self.spawn_new_session(config.clone()).await {
                        Ok(s) => s,
                        Err(e) => return Err(e),
                    };
                    match self.get_session(&snap.pty_id) {
                        Ok(s) => s,
                        Err(e) => return Err(e),
                    }
                } else {
                    existing
                }
            }
            None => {
                if config.cwd.trim().is_empty() {
                    return Err(PtyError::NotFound(format!(
                        "{}:{}",
                        config.thread_id, config.terminal_id
                    )));
                }
                let snap = match self.spawn_new_session(config).await {
                    Ok(s) => s,
                    Err(e) => return Err(e),
                };
                match self.get_session(&snap.pty_id) {
                    Ok(s) => s,
                    Err(e) => return Err(e),
                }
            }
        };

        self.subscribe_session(&session, true, max_history_bytes)
    }

    /// Attaches a read-only observer to an existing session without opening a new one.
    pub fn observe(
        &self,
        thread_id: &str,
        terminal_id: &str,
        max_history_bytes: Option<usize>,
    ) -> Result<PtyAttachHandle, PtyError> {
        let Some(session) = self.find_session(thread_id, terminal_id) else {
            return Err(PtyError::NotFound(format!("{thread_id}:{terminal_id}")));
        };
        self.subscribe_session(&session, false, max_history_bytes)
    }

    /// Detaches a subscriber by `pty_id` and `subscriber_id`, unblocking any waiting credit gate.
    pub fn detach(&self, pty_id: &str, subscriber_id: u64, is_attached: bool) {
        let Ok(session) = self.get_session(pty_id) else {
            return;
        };
        let (removed_attached, became_unsubscribed, is_exited_unsubscribed) = {
            let mut mutable = session.mutable.lock();
            let had_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
            let removed_attached = if is_attached {
                mutable.attached.remove(&subscriber_id).is_some()
            } else {
                mutable.observers.remove(&subscriber_id);
                false
            };
            let has_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
            let became_unsubscribed = had_subscribers && !has_subscribers;
            if became_unsubscribed {
                mutable.last_active_at = Instant::now();
            }
            let is_exited_unsubscribed = !has_subscribers && mutable.status != "running";
            (
                removed_attached,
                became_unsubscribed,
                is_exited_unsubscribed,
            )
        };
        if removed_attached {
            let (lock, cvar) = &*session.credit;
            if let Ok(mut tracker) = lock.lock() {
                tracker.attached_subscribers = tracker.attached_subscribers.saturating_sub(1);
                cvar.notify_all();
            }
        }
        if is_exited_unsubscribed {
            self.remove_if_exited_and_unsubscribed(&session);
        }
        if became_unsubscribed {
            self.poller_notify.notify_one();
        }
    }

    /// Replenishes flow-control credit for `pty_id`, unblocking the reader thread immediately.
    pub fn credit(&self, pty_id: &str, bytes: usize) -> Result<(), PtyError> {
        let session = match self.get_session(pty_id) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let (lock, cvar) = &*session.credit;
        if let Ok(mut tracker) = lock.lock() {
            tracker.available_credit = tracker.available_credit.saturating_add(bytes);
            cvar.notify_all();
        }
        Ok(())
    }

    /// Sends raw input bytes to the session's PTY master via its dedicated writer thread.
    pub fn write_bytes(&self, pty_id: &str, bytes: Vec<u8>) -> Result<(), PtyError> {
        let session = match self.get_session(pty_id) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let (writer_tx, needs_poller_wake) = {
            let mut mutable = session.mutable.lock();
            if mutable.status != "running" {
                return Err(PtyError::Io(format!("PTY {pty_id} is not running")));
            }
            let now = Instant::now();
            let has_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
            let was_polled = should_poll_subprocess(
                true,
                has_subscribers,
                mutable.last_written_at,
                now,
                RECENT_WRITE_POLL_WINDOW,
            );
            mutable.last_active_at = now;
            mutable.last_written_at = Some(now);
            (mutable.writer_tx.clone(), !was_polled)
        };
        let Some(tx) = writer_tx else {
            return Err(PtyError::Io(format!("PTY {pty_id} writer is unavailable")));
        };
        match tx.try_send(bytes) {
            Ok(()) => {
                if needs_poller_wake {
                    self.poller_notify.notify_one();
                }
                Ok(())
            }
            Err(mpsc::TrySendError::Full(_)) => {
                Err(PtyError::Io(format!("PTY {pty_id} write queue is full")))
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                Err(PtyError::Io(format!("PTY {pty_id} writer has closed")))
            }
        }
    }

    /// Resizes the PTY grid (`cols` x `rows`) and emits an `Activity` event.
    pub fn resize(&self, pty_id: &str, cols: u16, rows: u16) -> Result<(), PtyError> {
        let session = match self.get_session(pty_id) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let clamped_cols = clamp_cols(cols);
        let clamped_rows = clamp_rows(rows);

        let event = {
            let mut mutable = session.mutable.lock();
            if let Some(master) = mutable.master.as_ref()
                && let Err(err) = master.resize(PtySize {
                    rows: clamped_rows,
                    cols: clamped_cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
            {
                return Err(PtyError::Io(format!("resize failed: {err}")));
            }
            mutable.cols = clamped_cols;
            mutable.rows = clamped_rows;
            mutable.sequence = mutable.sequence.saturating_add(1);
            mutable.updated_at_ms = now_epoch_ms();
            mutable.last_active_at = Instant::now();
            let subproc = detect_foreground_subprocess(&mutable);
            mutable.has_running_subprocess = subproc;
            PtyLifecycleUpdate::Activity {
                pty_id: session.id.clone(),
                thread_id: session.thread_id.clone(),
                terminal_id: session.terminal_id.clone(),
                sequence: mutable.sequence,
                has_running_subprocess: subproc,
                label: mutable.label.clone(),
                cols: clamped_cols,
                rows: clamped_rows,
            }
        };
        let _ = session.event_tx.send(event);
        Ok(())
    }

    /// Clears buffered scrollback for `pty_id` and notifies attached viewers.
    pub fn clear(&self, pty_id: &str) -> Result<(), PtyError> {
        let session = match self.get_session(pty_id) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let event = {
            let mut mutable = session.mutable.lock();
            mutable.scrollback.clear();
            mutable.sequence = mutable.sequence.saturating_add(1);
            mutable.updated_at_ms = now_epoch_ms();
            mutable.last_active_at = Instant::now();
            PtyLifecycleUpdate::Cleared {
                pty_id: session.id.clone(),
                thread_id: session.thread_id.clone(),
                terminal_id: session.terminal_id.clone(),
                sequence: mutable.sequence,
            }
        };
        let _ = session.event_tx.send(event);
        Ok(())
    }

    /// Resolves the active `pty_id` for `(thread_id, terminal_id)`.
    pub fn pty_id_for_key(&self, thread_id: &str, terminal_id: &str) -> Option<String> {
        let Ok(guard) = self.by_key.read() else {
            return None;
        };
        guard
            .get(&(thread_id.to_string(), terminal_id.to_string()))
            .cloned()
    }

    /// Closes one specific terminal or all terminals belonging to `thread_id`.
    pub async fn close_for_thread(
        &self,
        thread_id: &str,
        terminal_id: Option<&str>,
    ) -> Result<(), PtyError> {
        let target_ids: Vec<String> = {
            let Ok(guard) = self.sessions.read() else {
                return Ok(());
            };
            guard
                .values()
                .filter(|s| {
                    s.thread_id == thread_id
                        && match terminal_id {
                            Some(tid) => s.terminal_id == tid,
                            None => true,
                        }
                })
                .map(|s| s.id.clone())
                .collect()
        };

        for pty_id in target_ids {
            if let Err(err) = self.close_session_by_id(&pty_id).await {
                return Err(err);
            }
        }
        Ok(())
    }

    /// Closes a specific PTY session by `pty_id`, killing its process group and reaping SQLite tracking.
    pub async fn close_session_by_id(&self, pty_id: &str) -> Result<(), PtyError> {
        let session = match self.sessions.write() {
            Ok(mut guard) => guard.remove(pty_id),
            Err(_) => None,
        };
        let Some(session) = session else {
            return Ok(());
        };
        if let Ok(mut guard) = self.by_key.write()
            && guard
                .get(&(session.thread_id.clone(), session.terminal_id.clone()))
                .is_some_and(|id| id == &session.id)
        {
            guard.remove(&(session.thread_id.clone(), session.terminal_id.clone()));
        }

        // Wake any reader stalled on zero subscriber credit.
        {
            let (lock, cvar) = &*session.credit;
            if let Ok(mut tracker) = lock.lock() {
                tracker.closed = true;
                cvar.notify_all();
            }
        }

        let (pgid, child_opt, proc_id_opt, seq) = {
            let mut mutable = session.mutable.lock();
            mutable.writer_tx = None;
            mutable.attached.clear();
            mutable.observers.clear();
            mutable.scrollback.clear();
            mutable.status = "exited".to_string();
            mutable.sequence = mutable.sequence.saturating_add(1);
            mutable.updated_at_ms = now_epoch_ms();
            let _ = mutable.master.take();
            (
                mutable.pgid,
                mutable.child.take(),
                mutable.proc_record_id.take(),
                mutable.sequence,
            )
        };

        // Closing the job stops the shell and everything it started; `kill` alone only ends
        // the shell.
        #[cfg(windows)]
        drop(session.mutable.lock().job.take());

        if child_opt.is_some() || pgid.is_some() {
            let mut ch = child_opt;
            let _ = tokio::task::spawn_blocking(move || {
                kill_session_process_group(pgid, ch.as_mut());
            })
            .await;
        }

        if let Some(proc_id) = proc_id_opt
            && let Err(err) = self.store.unregister_process(&proc_id).await
        {
            warn!(pty_id = %session.id, error = %err, "failed to unregister PTY process on close");
        }

        let _ = session.event_tx.send(PtyLifecycleUpdate::Closed {
            pty_id: session.id.clone(),
            thread_id: session.thread_id.clone(),
            terminal_id: session.terminal_id.clone(),
            sequence: seq,
        });
        let _ = self.metadata_tx.send(PtyMetadataUpdate::Remove {
            thread_id: session.thread_id.clone(),
            terminal_id: session.terminal_id.clone(),
        });

        Ok(())
    }

    /// Deterministic teardown of all running PTY sessions on daemon shutdown.
    pub async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.poller_notify.notify_one();
        let ids: Vec<String> = match self.sessions.read() {
            Ok(guard) => guard.keys().cloned().collect(),
            Err(_) => Vec::new(),
        };
        for id in ids {
            let _ = self.close_session_by_id(&id).await;
        }
    }

    fn remove_if_exited_and_unsubscribed(&self, session: &Arc<PtySession>) -> bool {
        let removed = match self.sessions.write() {
            Ok(mut guard) => {
                let should_remove = {
                    let mut mutable = session.mutable.lock();
                    let ready = mutable.status != "running"
                        && mutable.attached.is_empty()
                        && mutable.observers.is_empty();
                    if ready {
                        mutable.scrollback.clear();
                    }
                    ready
                };
                if should_remove {
                    guard.remove(&session.id).is_some()
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        if !removed {
            return false;
        }
        if let Ok(mut guard) = self.by_key.write()
            && guard
                .get(&(session.thread_id.clone(), session.terminal_id.clone()))
                .is_some_and(|id| id == &session.id)
        {
            guard.remove(&(session.thread_id.clone(), session.terminal_id.clone()));
        }
        let _ = self.metadata_tx.send(PtyMetadataUpdate::Remove {
            thread_id: session.thread_id.clone(),
            terminal_id: session.terminal_id.clone(),
        });
        true
    }

    async fn reap_inactive_sessions(&self) {
        let sessions_list: Vec<Arc<PtySession>> = match self.sessions.read() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(_) => return,
        };
        if sessions_list.is_empty() {
            return;
        }
        let now = Instant::now();
        let candidates: Vec<SessionReapCandidate> = sessions_list
            .iter()
            .map(|session| {
                let mutable = session.mutable.lock();
                SessionReapCandidate {
                    pty_id: session.id.clone(),
                    is_running: mutable.status == "running",
                    has_subscribers: !mutable.attached.is_empty() || !mutable.observers.is_empty(),
                    last_active_at: mutable.last_active_at,
                }
            })
            .collect();
        let to_reap = select_sessions_to_reap(
            &candidates,
            now,
            self.inactive_session_idle_ttl,
            self.max_inactive_sessions,
        );
        for pty_id in to_reap {
            // Re-check under the session lock so a concurrent attach is never closed.
            let still_unsubscribed = match self.get_session(&pty_id) {
                Ok(session) => {
                    let mutable = session.mutable.lock();
                    mutable.attached.is_empty() && mutable.observers.is_empty()
                }
                Err(_) => false,
            };
            if still_unsubscribed {
                let _ = self.close_session_by_id(&pty_id).await;
            }
        }
    }

    fn poll_active_sessions(&self) -> (bool, Option<Duration>) {
        let sessions_list: Vec<Arc<PtySession>> = match self.sessions.read() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(_) => return (false, None),
        };
        if sessions_list.is_empty() {
            return (false, None);
        }

        let now = Instant::now();
        let mut has_active_poll_targets = false;
        let mut earliest_idle_wakeup: Option<Duration> = None;

        for session in sessions_list {
            let (changed_event, changed_summary) = {
                let mut mutable = session.mutable.lock();
                if mutable.status != "running" {
                    continue;
                }
                let has_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
                let should_poll = should_poll_subprocess(
                    true,
                    has_subscribers,
                    mutable.last_written_at,
                    now,
                    RECENT_WRITE_POLL_WINDOW,
                );
                if !should_poll {
                    let remaining = self
                        .inactive_session_idle_ttl
                        .saturating_sub(now.saturating_duration_since(mutable.last_active_at));
                    earliest_idle_wakeup = Some(match earliest_idle_wakeup {
                        Some(current) => current.min(remaining),
                        None => remaining,
                    });
                    continue;
                }
                has_active_poll_targets = true;
                let subproc = detect_foreground_subprocess(&mutable);
                if subproc != mutable.has_running_subprocess {
                    mutable.has_running_subprocess = subproc;
                    mutable.sequence = mutable.sequence.saturating_add(1);
                    mutable.updated_at_ms = now_epoch_ms();
                    let ev = PtyLifecycleUpdate::Activity {
                        pty_id: session.id.clone(),
                        thread_id: session.thread_id.clone(),
                        terminal_id: session.terminal_id.clone(),
                        sequence: mutable.sequence,
                        has_running_subprocess: subproc,
                        label: mutable.label.clone(),
                        cols: mutable.cols,
                        rows: mutable.rows,
                    };
                    let sum = summary_from_session(&session, &mutable);
                    (Some(ev), Some(sum))
                } else {
                    (None, None)
                }
            };
            if let Some(ev) = changed_event {
                let _ = session.event_tx.send(ev);
            }
            if let Some(sum) = changed_summary {
                let _ = self.metadata_tx.send(PtyMetadataUpdate::Upsert(sum));
            }
        }

        (has_active_poll_targets, earliest_idle_wakeup)
    }

    fn find_session(&self, thread_id: &str, terminal_id: &str) -> Option<Arc<PtySession>> {
        let pty_id = {
            let Ok(guard) = self.by_key.read() else {
                return None;
            };
            let Some(id) = guard
                .get(&(thread_id.to_string(), terminal_id.to_string()))
                .cloned()
            else {
                return None;
            };
            id
        };
        let Ok(sessions) = self.sessions.read() else {
            return None;
        };
        sessions.get(&pty_id).cloned()
    }

    fn get_session(&self, pty_id: &str) -> Result<Arc<PtySession>, PtyError> {
        let Ok(guard) = self.sessions.read() else {
            return Err(PtyError::NotFound(pty_id.to_string()));
        };
        match guard.get(pty_id) {
            Some(s) => Ok(Arc::clone(s)),
            None => Err(PtyError::NotFound(pty_id.to_string())),
        }
    }

    fn subscribe_session(
        &self,
        session: &Arc<PtySession>,
        is_attached: bool,
        max_history_bytes: Option<usize>,
    ) -> Result<PtyAttachHandle, PtyError> {
        let subscriber_id = self.next_sub_id.fetch_add(1, Ordering::SeqCst);
        let channel_capacity = if is_attached {
            ATTACHED_OUTPUT_CHANNEL_CAPACITY
        } else {
            OBSERVER_OUTPUT_CHANNEL_CAPACITY
        };
        let (output_tx, output_rx) = tokio_mpsc::channel(channel_capacity);
        let event_rx = session.event_tx.subscribe();

        if is_attached {
            let (lock, cvar) = &*session.credit;
            if let Ok(mut tracker) = lock.lock() {
                if tracker.attached_subscribers == 0 {
                    tracker.available_credit = session.initial_credit_bytes;
                }
                tracker.attached_subscribers = tracker.attached_subscribers.saturating_add(1);
                cvar.notify_all();
            }
        }

        let (snapshot, became_subscribed) = {
            let mut mutable = session.mutable.lock();
            let had_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
            mutable.last_active_at = Instant::now();
            if is_attached {
                mutable.attached.insert(subscriber_id, output_tx);
            } else {
                mutable.observers.insert(subscriber_id, output_tx);
            }
            (
                snapshot_from_session(session, &mutable, max_history_bytes),
                !had_subscribers,
            )
        };

        if became_subscribed {
            self.poller_notify.notify_one();
        }

        Ok(PtyAttachHandle {
            pty_id: session.id.clone(),
            snapshot,
            output_rx,
            event_rx,
            subscriber_id,
            is_attached,
        })
    }

    async fn spawn_new_session(
        self: &Arc<Self>,
        config: PtySessionConfig,
    ) -> Result<PtySnapshot, PtyError> {
        if config.thread_id.trim().is_empty() || config.terminal_id.trim().is_empty() {
            return Err(PtyError::InvalidInput(
                "threadId and terminalId are required".to_string(),
            ));
        }
        let cwd_trimmed = config.cwd.trim();
        if cwd_trimmed.is_empty() {
            return Err(PtyError::InvalidInput("cwd is required".to_string()));
        }
        let cwd_path = Path::new(cwd_trimmed);
        if !cwd_path.exists() {
            return Err(PtyError::CwdNotFound(cwd_trimmed.to_string()));
        }
        if !cwd_path.is_dir() {
            return Err(PtyError::CwdNotDirectory(cwd_trimmed.to_string()));
        }

        let cols = clamp_cols(config.cols);
        let rows = clamp_rows(config.rows);
        let pty_id = Uuid::new_v4().to_string();
        let shell = default_shell();
        let label = match config
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(l) => l.to_string(),
            None => match Path::new(&shell).file_name().and_then(|n| n.to_str()) {
                Some(name) if !name.is_empty() => name.to_string(),
                _ => "shell".to_string(),
            },
        };

        let mut env_map = self.env_resolver.current_env();
        env_map.insert("TERM".to_string(), "xterm-256color".to_string());
        env_map.insert("COLORTERM".to_string(), "truecolor".to_string());
        for (k, v) in config.env {
            if sanitize_env_key(&k) {
                env_map.insert(k, v);
            }
        }

        let pty_system = native_pty_system();
        let pair = match pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(pair) => pair,
            Err(err) => return Err(PtyError::SpawnFailed(format!("openpty failed: {err}"))),
        };

        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(cwd_path);
        cmd.env_clear();
        for (k, v) in &env_map {
            cmd.env(k, v);
        }

        let child = match pair.slave.spawn_command(cmd) {
            Ok(child) => child,
            Err(err) => {
                return Err(PtyError::SpawnFailed(format!(
                    "spawn {shell} failed: {err}"
                )));
            }
        };
        // Before the shell can start anything: what it starts before joining stays outside.
        #[cfg(windows)]
        let job = assign_kill_on_close_job(child.as_ref());
        drop(pair.slave);

        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(err) => {
                return Err(PtyError::SpawnFailed(format!(
                    "clone PTY reader failed: {err}"
                )));
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(err) => {
                return Err(PtyError::SpawnFailed(format!(
                    "take PTY writer failed: {err}"
                )));
            }
        };

        let leader_pid = child.process_id();
        #[cfg(unix)]
        let master_group = pair.master.process_group_leader();
        #[cfg(not(unix))]
        let master_group: Option<i32> = None;
        let pgid = master_group.or_else(|| leader_pid.and_then(|p| i32::try_from(p).ok()));

        let proc_record_id = if let Some(pid) = leader_pid {
            let start_time =
                match tokio::task::spawn_blocking(move || lookup_process_start_time(pid)).await {
                    Ok(t) => t,
                    Err(_) => 0,
                };
            let pgid_i32 = match pgid {
                Some(v) => v,
                None => match i32::try_from(pid) {
                    Ok(v) => v,
                    Err(_) => 0,
                },
            };
            let pgid_i64 = i64::from(pgid_i32);
            match self
                .store
                .register_process(
                    Some(&config.thread_id),
                    "pty",
                    pgid_i64,
                    i64::from(pid),
                    start_time,
                )
                .await
            {
                Ok(id) => Some(id),
                Err(err) => {
                    warn!(error = %err, "failed to record PTY process row");
                    None
                }
            }
        } else {
            None
        };

        let (writer_tx, writer_rx) = mpsc::sync_channel::<Vec<u8>>(256);
        let writer_pty_id = pty_id.clone();
        if let Err(err) = std::thread::Builder::new()
            .name(format!("pty-writer-{writer_pty_id}"))
            .spawn(move || {
                while let Ok(bytes) = writer_rx.recv() {
                    if let Err(err) = writer.write_all(&bytes) {
                        debug!(pty_id = %writer_pty_id, error = %err, "PTY writer write failed");
                        break;
                    }
                    let _ = writer.flush();
                }
            })
        {
            return Err(PtyError::SpawnFailed(format!(
                "spawn writer thread failed: {err}"
            )));
        }

        let (event_tx, _) = broadcast::channel(128);
        let now_ms = now_epoch_ms();
        let now_instant = Instant::now();
        let session = Arc::new(PtySession {
            id: pty_id.clone(),
            thread_id: config.thread_id.clone(),
            terminal_id: config.terminal_id.clone(),
            cwd: cwd_trimmed.to_string(),
            worktree_path: config.worktree_path.clone(),
            initial_credit_bytes: self.initial_credit_bytes,
            credit: Arc::new((
                Mutex::new(CreditTracker {
                    attached_subscribers: 0,
                    available_credit: self.initial_credit_bytes,
                    closed: false,
                }),
                Condvar::new(),
            )),
            mutable: ParkingMutex::new(SessionMutable {
                master: Some(pair.master),
                child: Some(child),
                leader_pid,
                pgid,
                proc_record_id,
                cols,
                rows,
                status: "running".to_string(),
                exit_code: None,
                exit_signal: None,
                has_running_subprocess: false,
                error: None,
                label,
                updated_at_ms: now_ms,
                last_active_at: now_instant,
                last_written_at: None,
                sequence: 0,
                scrollback: ScrollbackRingBuffer::new(SCROLLBACK_CAPACITY_BYTES),
                writer_tx: Some(writer_tx),
                attached: HashMap::new(),
                observers: HashMap::new(),
                #[cfg(windows)]
                job,
            }),
            event_tx,
        });

        self.ensure_shared_poller_started();
        self.reap_inactive_sessions().await;

        {
            if let Ok(mut guard) = self.sessions.write() {
                guard.insert(pty_id.clone(), Arc::clone(&session));
            }
            if let Ok(mut guard) = self.by_key.write() {
                guard.insert(
                    (session.thread_id.clone(), session.terminal_id.clone()),
                    pty_id.clone(),
                );
            }
        }
        self.poller_notify.notify_one();

        let summary = {
            let mutable = session.mutable.lock();
            summary_from_session(&session, &mutable)
        };
        let _ = self.metadata_tx.send(PtyMetadataUpdate::Upsert(summary));

        if let Err(err) = self.spawn_reader_and_monitor(&session, reader) {
            return Err(err);
        }

        let snapshot = {
            let mutable = session.mutable.lock();
            snapshot_from_session(&session, &mutable, None)
        };
        Ok(snapshot)
    }

    fn spawn_reader_and_monitor(
        self: &Arc<Self>,
        session: &Arc<PtySession>,
        mut reader: Box<dyn Read + Send>,
    ) -> Result<(), PtyError> {
        let (chunk_tx, chunk_rx) = mpsc::sync_channel::<Vec<u8>>(4);
        let raw_pty_id = session.id.clone();
        if let Err(err) = std::thread::Builder::new()
            .name(format!("pty-raw-{raw_pty_id}"))
            .spawn(move || {
                let mut buf = [0u8; READER_CHUNK_BYTES];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let Some(slice) = buf.get(..n) else {
                                break;
                            };
                            if chunk_tx.send(slice.to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            debug!(pty_id = %raw_pty_id, error = %err, "PTY reader ended");
                            break;
                        }
                    }
                }
            })
        {
            return Err(PtyError::SpawnFailed(format!(
                "spawn reader thread failed: {err}"
            )));
        }

        let pump_manager = Arc::clone(self);
        let pump_session = Arc::clone(session);
        let tokio_handle = tokio::runtime::Handle::current();
        if let Err(err) = std::thread::Builder::new()
            .name(format!("pty-pump-{}", session.id))
            .spawn(move || {
                pump_pty_output(&pump_manager, &pump_session, chunk_rx, &tokio_handle);
            })
        {
            return Err(PtyError::SpawnFailed(format!(
                "spawn pump thread failed: {err}"
            )));
        }

        Ok(())
    }
}

/// Shared background poller for the entire `PtyManager`.
///
/// Enforces idle TTL / LRU reaping and polls `detect_foreground_subprocess` only for
/// running sessions that have subscribers or were written to recently. Parks completely
/// idle when there are no active poll targets.
async fn run_shared_poller(manager_weak: Weak<PtyManager>, notify: Arc<Notify>) {
    loop {
        let Some(manager) = manager_weak.upgrade() else {
            break;
        };
        if manager.shutting_down.load(Ordering::SeqCst) {
            break;
        }

        manager.reap_inactive_sessions().await;
        let (has_active_poll_targets, next_idle_wakeup) = manager.poll_active_sessions();

        // Release strong Arc before sleeping so dropping `PtyManager` can stop this task.
        drop(manager);

        if has_active_poll_targets {
            let _ = tokio::time::timeout(SUBPROCESS_POLL_INTERVAL, notify.notified()).await;
        } else if let Some(delay) = next_idle_wakeup {
            let _ = tokio::time::timeout(delay, notify.notified()).await;
        } else {
            notify.notified().await;
        }
    }
}

fn wait_for_credit_and_deduct(credit: &(Mutex<CreditTracker>, Condvar), bytes_len: usize) -> bool {
    let (lock, cvar) = credit;
    let Ok(mut guard) = lock.lock() else {
        return false;
    };
    while !guard.closed && guard.attached_subscribers > 0 && guard.available_credit == 0 {
        guard = match cvar.wait(guard) {
            Ok(g) => g,
            Err(_) => return false,
        };
    }
    if guard.closed {
        return false;
    }
    if guard.attached_subscribers > 0 {
        guard.available_credit = guard.available_credit.saturating_sub(bytes_len);
    }
    true
}

fn pump_pty_output(
    manager: &Arc<PtyManager>,
    session: &Arc<PtySession>,
    chunk_rx: mpsc::Receiver<Vec<u8>>,
    tokio_handle: &tokio::runtime::Handle,
) {
    let mut attached_senders: Vec<(u64, tokio_mpsc::Sender<Vec<u8>>)> = Vec::new();
    let mut observer_senders: Vec<(u64, tokio_mpsc::Sender<Vec<u8>>)> = Vec::new();

    while let Ok(first) = chunk_rx.recv() {
        let mut batch = first;
        let deadline = Instant::now() + COALESCE_WINDOW;
        let mut eof_after_batch = false;

        while batch.len() < MAX_COALESCED_BATCH_BYTES {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match chunk_rx.recv_timeout(remaining) {
                Ok(more) => batch.extend_from_slice(&more),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    eof_after_batch = true;
                    break;
                }
            }
        }

        if !wait_for_credit_and_deduct(&session.credit, batch.len()) {
            break;
        }

        // Collect subscriber senders under the lock, release it immediately, then clone and
        // non-blockingly send outside the lock so slow receivers never contend on `mutable`.
        attached_senders.clear();
        observer_senders.clear();
        {
            let mut mutable = session.mutable.lock();
            mutable.scrollback.push(&batch);
            mutable.sequence = mutable.sequence.saturating_add(1);
            mutable.updated_at_ms = now_epoch_ms();
            attached_senders.extend(mutable.attached.iter().map(|(id, tx)| (*id, tx.clone())));
            observer_senders.extend(mutable.observers.iter().map(|(id, tx)| (*id, tx.clone())));
        }

        let dropped_attached = send_output_batch_to_attached_with_timeout(
            &attached_senders,
            &batch,
            ATTACHED_SEND_TIMEOUT,
            &mut || {
                let (lock, _) = &*session.credit;
                match lock.lock() {
                    Ok(g) => g.closed,
                    Err(_) => true,
                }
            },
        );
        let dropped_observers = fanout_output_batch(&observer_senders, &batch);
        // Drop local sender clones before removing dropped subscribers so their channels close.
        attached_senders.clear();
        observer_senders.clear();

        if !dropped_attached.is_empty() || !dropped_observers.is_empty() {
            let (removed_attached_count, became_unsubscribed) = {
                let mut mutable = session.mutable.lock();
                let had_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
                let mut removed_attached = 0usize;
                for id in dropped_attached {
                    if mutable.attached.remove(&id).is_some() {
                        removed_attached = removed_attached.saturating_add(1);
                    }
                }
                for id in dropped_observers {
                    let _ = mutable.observers.remove(&id);
                }
                let has_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
                let became_unsubscribed = had_subscribers && !has_subscribers;
                if became_unsubscribed {
                    mutable.last_active_at = Instant::now();
                }
                (removed_attached, became_unsubscribed)
            };
            if removed_attached_count > 0 {
                let (lock, cvar) = &*session.credit;
                if let Ok(mut tracker) = lock.lock() {
                    tracker.attached_subscribers = tracker
                        .attached_subscribers
                        .saturating_sub(removed_attached_count);
                    cvar.notify_all();
                }
            }
            if became_unsubscribed {
                manager.poller_notify.notify_one();
            }
        }

        if eof_after_batch {
            break;
        }
    }

    // Reap exit status if session wasn't already explicitly closed.
    let child_to_wait = {
        let mut mutable = session.mutable.lock();
        let closed = {
            let (lock, _) = &*session.credit;
            match lock.lock() {
                Ok(g) => g.closed,
                Err(_) => false,
            }
        };
        if closed { None } else { mutable.child.take() }
    };

    let waited_exit_code = if let Some(mut child) = child_to_wait {
        match child.wait() {
            Ok(status) => i32::try_from(status.exit_code()).ok(),
            Err(_) => None,
        }
    } else {
        None
    };

    let (was_closed_explicitly, has_subscribers, proc_id_opt, exited_event, exited_summary) = {
        let mut mutable = session.mutable.lock();
        let closed = {
            let (lock, _) = &*session.credit;
            match lock.lock() {
                Ok(g) => g.closed,
                Err(_) => false,
            }
        };
        if closed {
            (true, false, None, None, None)
        } else {
            // Release master FD immediately on shell exit; only release scrollback memory
            // right away when no subscribers remain so attached clients keep exited history.
            let _ = mutable.master.take();
            let has_subscribers = !mutable.attached.is_empty() || !mutable.observers.is_empty();
            if !has_subscribers {
                mutable.scrollback.clear();
            }
            mutable.writer_tx = None;
            mutable.status = "exited".to_string();
            mutable.exit_code = waited_exit_code;
            mutable.has_running_subprocess = false;
            mutable.sequence = mutable.sequence.saturating_add(1);
            mutable.updated_at_ms = now_epoch_ms();
            let ev = PtyLifecycleUpdate::Exited {
                pty_id: session.id.clone(),
                thread_id: session.thread_id.clone(),
                terminal_id: session.terminal_id.clone(),
                sequence: mutable.sequence,
                exit_code: waited_exit_code,
                exit_signal: mutable.exit_signal,
            };
            let sum = summary_from_session(session, &mutable);
            (
                false,
                has_subscribers,
                mutable.proc_record_id.take(),
                Some(ev),
                Some(sum),
            )
        }
    };

    if !was_closed_explicitly {
        if let Some(proc_id) = proc_id_opt {
            let store = manager.store.clone();
            tokio_handle.spawn(async move {
                let _ = store.unregister_process(&proc_id).await;
            });
        }
        if let Some(ev) = exited_event {
            let _ = session.event_tx.send(ev);
        }
        if has_subscribers {
            if let Some(sum) = exited_summary {
                let _ = manager.metadata_tx.send(PtyMetadataUpdate::Upsert(sum));
            }
        } else {
            // Remove exited sessions from manager tables once no subscribers remain.
            let removed = manager.remove_if_exited_and_unsubscribed(session);
            if !removed && let Some(sum) = exited_summary {
                let _ = manager.metadata_tx.send(PtyMetadataUpdate::Upsert(sum));
            }
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn select_sessions_to_reap_reaps_exited_unsubscribed_only() {
        let now = Instant::now();
        let candidates = vec![
            SessionReapCandidate {
                pty_id: "exited-no-subs".to_string(),
                is_running: false,
                has_subscribers: false,
                last_active_at: now,
            },
            SessionReapCandidate {
                pty_id: "exited-with-subs".to_string(),
                is_running: false,
                has_subscribers: true,
                last_active_at: now,
            },
            SessionReapCandidate {
                pty_id: "running-no-subs".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: now,
            },
        ];

        let reaped = select_sessions_to_reap(&candidates, now, INACTIVE_SESSION_IDLE_TTL, 32);
        assert_eq!(reaped, vec!["exited-no-subs".to_string()]);
    }

    #[test]
    fn select_sessions_to_reap_enforces_idle_ttl_without_touching_subscribed() {
        let base = Instant::now();
        let ttl = Duration::from_secs(60);
        let now = base + Duration::from_secs(120);

        let candidates = vec![
            SessionReapCandidate {
                pty_id: "active-old".to_string(),
                is_running: true,
                has_subscribers: true,
                last_active_at: base,
            },
            SessionReapCandidate {
                pty_id: "idle-expired".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(10),
            },
            SessionReapCandidate {
                pty_id: "idle-at-boundary".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(60),
            },
            SessionReapCandidate {
                pty_id: "idle-fresh".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(90),
            },
        ];

        let reaped = select_sessions_to_reap(&candidates, now, ttl, 32);
        assert_eq!(
            reaped,
            vec!["idle-expired".to_string(), "idle-at-boundary".to_string(),]
        );
    }

    #[test]
    fn select_sessions_to_reap_enforces_lru_cap_on_inactive_sessions() {
        let base = Instant::now();
        let ttl = Duration::from_secs(1800);
        let now = base + Duration::from_secs(100);

        let candidates = vec![
            SessionReapCandidate {
                pty_id: "sub-oldest".to_string(),
                is_running: true,
                has_subscribers: true,
                last_active_at: base,
            },
            SessionReapCandidate {
                pty_id: "inactive-3".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(30),
            },
            SessionReapCandidate {
                pty_id: "inactive-1".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(10),
            },
            SessionReapCandidate {
                pty_id: "inactive-4".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(40),
            },
            SessionReapCandidate {
                pty_id: "inactive-2".to_string(),
                is_running: true,
                has_subscribers: false,
                last_active_at: base + Duration::from_secs(20),
            },
        ];

        let reaped = select_sessions_to_reap(&candidates, now, ttl, 2);
        assert_eq!(
            reaped,
            vec!["inactive-1".to_string(), "inactive-2".to_string()]
        );
    }

    #[test]
    fn should_poll_subprocess_only_checks_subscribed_or_recently_written_running_ptys() {
        let base = Instant::now();
        let window = Duration::from_secs(10);

        // Exited sessions are never polled even with subscribers or recent writes.
        assert!(!should_poll_subprocess(
            false,
            true,
            Some(base),
            base,
            window
        ));

        // Subscribed running sessions are always polled.
        assert!(should_poll_subprocess(true, true, None, base, window));

        // Unsubscribed running sessions are polled only within the recent-write window.
        assert!(!should_poll_subprocess(true, false, None, base, window));
        assert!(should_poll_subprocess(
            true,
            false,
            Some(base),
            base + Duration::from_secs(9),
            window
        ));
        assert!(!should_poll_subprocess(
            true,
            false,
            Some(base),
            base + Duration::from_secs(10),
            window
        ));
    }

    #[test]
    fn attached_send_waits_for_full_channel_and_reports_closed_receivers() {
        let (attached_tx, mut attached_rx) = tokio_mpsc::channel::<Vec<u8>>(1);
        let (closed_tx, closed_rx) = tokio_mpsc::channel::<Vec<u8>>(1);
        drop(closed_rx);
        let senders = vec![(1, attached_tx), (2, closed_tx)];

        assert_eq!(send_output_batch_to_attached(&senders, b"one"), vec![2]);

        // The channel is now full: the next send must wait for the consumer, not drop it.
        let drainer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let first = attached_rx.blocking_recv();
            let second = attached_rx.blocking_recv();
            (first, second)
        });
        let live: Vec<(u64, tokio_mpsc::Sender<Vec<u8>>)> =
            senders.into_iter().filter(|(id, _)| *id == 1).collect();
        assert!(send_output_batch_to_attached(&live, b"two").is_empty());
        drop(live);

        match drainer.join() {
            Ok((first, second)) => {
                assert_eq!(first, Some(b"one".to_vec()));
                assert_eq!(second, Some(b"two".to_vec()));
            }
            Err(_) => panic!("drainer thread panicked"),
        }
    }

    #[test]
    fn fanout_output_batch_drops_full_and_closed_channels_without_blocking() {
        let (slow_tx, mut slow_rx) = tokio_mpsc::channel::<Vec<u8>>(2);
        let (fast_tx, mut fast_rx) = tokio_mpsc::channel::<Vec<u8>>(8);
        let (closed_tx, closed_rx) = tokio_mpsc::channel::<Vec<u8>>(2);
        drop(closed_rx);

        let senders = vec![(1, slow_tx), (2, fast_tx), (3, closed_tx)];

        // Batch 1: slow (1/2) and fast (1/8) succeed; closed (3) is reported dropped.
        let dropped_1 = fanout_output_batch(&senders, b"chunk-1");
        assert_eq!(dropped_1, vec![3]);

        // Batch 2: slow (2/2) fills to capacity; fast (2/8) succeeds.
        let active_senders: Vec<(u64, tokio_mpsc::Sender<Vec<u8>>)> =
            senders.into_iter().filter(|(id, _)| *id != 3).collect();
        let dropped_2 = fanout_output_batch(&active_senders, b"chunk-2");
        assert!(dropped_2.is_empty());

        // Batch 3: slow is full and gets dropped without blocking; fast still receives chunk-3.
        let dropped_3 = fanout_output_batch(&active_senders, b"chunk-3");
        assert_eq!(dropped_3, vec![1]);

        // Drop all senders for the slow observer, simulating removal from `SessionMutable`.
        let remaining_senders: Vec<(u64, tokio_mpsc::Sender<Vec<u8>>)> = active_senders
            .into_iter()
            .filter(|(id, _)| *id != 1)
            .collect();
        let dropped_4 = fanout_output_batch(&remaining_senders, b"chunk-4");
        assert!(dropped_4.is_empty());
        drop(remaining_senders);

        // Slow observer drains its 2 buffered batches and then sees channel close (`Disconnected`).
        assert_eq!(slow_rx.try_recv().ok(), Some(b"chunk-1".to_vec()));
        assert_eq!(slow_rx.try_recv().ok(), Some(b"chunk-2".to_vec()));
        assert!(matches!(
            slow_rx.try_recv(),
            Err(tokio_mpsc::error::TryRecvError::Disconnected)
        ));

        // Fast subscriber received all 4 batches intact.
        assert_eq!(fast_rx.try_recv().ok(), Some(b"chunk-1".to_vec()));
        assert_eq!(fast_rx.try_recv().ok(), Some(b"chunk-2".to_vec()));
        assert_eq!(fast_rx.try_recv().ok(), Some(b"chunk-3".to_vec()));
        assert_eq!(fast_rx.try_recv().ok(), Some(b"chunk-4".to_vec()));
    }

    #[test]
    fn stalled_attached_subscriber_does_not_block_healthy_peer_and_drops_on_timeout() {
        let (stalled_tx, _stalled_rx) = tokio_mpsc::channel::<Vec<u8>>(1);
        assert!(stalled_tx.try_send(b"full".to_vec()).is_ok());

        let (healthy_tx, mut healthy_rx) = tokio_mpsc::channel::<Vec<u8>>(4);
        let senders = vec![(1, stalled_tx), (2, healthy_tx)];

        let started = Instant::now();
        let dropped = send_output_batch_to_attached_with_timeout(
            &senders,
            b"batch",
            Duration::from_millis(30),
            &mut || false,
        );
        let elapsed = started.elapsed();

        assert_eq!(dropped, vec![1]);
        assert_eq!(healthy_rx.try_recv().ok(), Some(b"batch".to_vec()));
        assert!(
            elapsed < Duration::from_secs(1),
            "timed out send took unexpectedly long: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn exited_session_retains_scrollback_while_subscribed_and_clears_when_unsubscribed() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let db = match kingscode_core::CoreDb::open(dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("failed to open CoreDb: {err}"),
        };
        let store = CoreStore::new(db);
        let env = EnvResolver::new(dir.path().to_path_buf(), Vec::new());
        let manager = PtyManager::with_initial_credit(store, env, 64 * 1024);

        let (event_tx, _) = broadcast::channel(8);
        let (sub_tx, _sub_rx) = tokio_mpsc::channel::<Vec<u8>>(4);
        let mut attached = HashMap::new();
        attached.insert(1, sub_tx);
        let mut scrollback = ScrollbackRingBuffer::new(SCROLLBACK_CAPACITY_BYTES);
        scrollback.push(b"retained output\n");

        let session = Arc::new(PtySession {
            id: "pty-exited-1".to_string(),
            thread_id: "thread-1".to_string(),
            terminal_id: "term-1".to_string(),
            cwd: dir.path().to_string_lossy().into_owned(),
            worktree_path: None,
            initial_credit_bytes: 64 * 1024,
            credit: Arc::new((
                Mutex::new(CreditTracker {
                    attached_subscribers: 1,
                    available_credit: 64 * 1024,
                    closed: false,
                }),
                Condvar::new(),
            )),
            mutable: ParkingMutex::new(SessionMutable {
                master: None,
                child: None,
                leader_pid: None,
                pgid: None,
                proc_record_id: None,
                cols: 80,
                rows: 24,
                status: "exited".to_string(),
                exit_code: Some(0),
                exit_signal: None,
                has_running_subprocess: false,
                error: None,
                label: "zsh".to_string(),
                updated_at_ms: now_epoch_ms(),
                last_active_at: Instant::now(),
                last_written_at: None,
                sequence: 1,
                scrollback,
                writer_tx: None,
                attached,
                observers: HashMap::new(),
                #[cfg(windows)]
                job: None,
            }),
            event_tx,
        });

        if let Ok(mut guard) = manager.sessions.write() {
            guard.insert(session.id.clone(), Arc::clone(&session));
        }
        if let Ok(mut guard) = manager.by_key.write() {
            guard.insert(
                (session.thread_id.clone(), session.terminal_id.clone()),
                session.id.clone(),
            );
        }

        assert!(!manager.remove_if_exited_and_unsubscribed(&session));
        assert_eq!(
            session.mutable.lock().scrollback.snapshot_bytes(),
            b"retained output\n"
        );

        manager.detach(&session.id, 1, true);

        assert!(manager.get_session(&session.id).is_err());
        assert!(
            session
                .mutable
                .lock()
                .scrollback
                .snapshot_bytes()
                .is_empty()
        );
    }
}

#[cfg(all(test, windows))]
mod windows_job_tests {
    use super::*;

    fn is_running(pid: usize) -> bool {
        let mut sys = System::new();
        let sys_pid = Pid::from(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[sys_pid]), true);
        sys.process(sys_pid).is_some()
    }

    /// The job sees what a terminal's shell starts, and closing it (as closing the terminal or
    /// KingsCode dying does) stops the shell and those processes.
    #[test]
    fn kill_on_close_job_tracks_and_stops_what_the_shell_started() {
        let pair = match native_pty_system().openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(pair) => pair,
            Err(err) => panic!("openpty failed: {err}"),
        };
        // A shell running a long command, like a dev server.
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.args(["/d", "/c", "ping -n 30 127.0.0.1 >nul"]);
        let mut shell = match pair.slave.spawn_command(cmd) {
            Ok(child) => child,
            Err(err) => panic!("failed to spawn the shell: {err}"),
        };
        let Some(job) = assign_kill_on_close_job(shell.as_ref()) else {
            panic!("the shell should join a job");
        };
        // Act as the terminal: drain the output and answer the cursor-position query (`ESC[6n`)
        // the pseudo console sends at startup. Until it gets an answer, the shell does not run.
        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(err) => panic!("clone PTY reader failed: {err}"),
        };
        let mut writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(err) => panic!("take PTY writer failed: {err}"),
        };
        std::thread::spawn(move || {
            let mut buf = [0_u8; 4096];
            let mut seen: Vec<u8> = Vec::new();
            while let Ok(read) = reader.read(&mut buf) {
                if read == 0 {
                    break;
                }
                seen.extend(buf.iter().take(read));
                if seen.windows(4).any(|window| window == b"\x1b[6n") {
                    seen.clear();
                    let _ = writer.write_all(b"\x1b[1;1R");
                    let _ = writer.flush();
                }
            }
        });
        // The pseudo console must stay open while the shell runs.
        let _master = pair.master;

        let mut started = false;
        for _ in 0..50 {
            if job_runs_more_than_the_shell(&job) {
                started = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(started, "ping should run inside the shell's job");
        let pids = match job.query_process_id_list() {
            Ok(pids) => pids,
            Err(err) => panic!("failed to list the job's processes: {err}"),
        };

        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match shell.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(None) => panic!("closing the job did not stop the shell"),
                Err(err) => panic!("failed to wait for the shell: {err}"),
            }
        }
        for _ in 0..50 {
            if !pids.iter().any(|pid| is_running(*pid)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("closing the job left processes running: {pids:?}");
    }
}
