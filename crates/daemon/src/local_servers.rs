//! Local dev-server discovery for the in-app browser preview (`local_servers.subscribe`).
//!
//! While at least one WebSocket client is subscribed, discovers listening TCP sockets scoped to
//! KingsCode's own tracked child process trees (`ps` to locate descendants of PTY sessions, agent
//! process groups, and setup/action groups, then targeted `lsof -a -nP -p <pids> -iTCP
//! -sTCP:LISTEN -F pcn` on macOS, with bounded timeouts), backs off adaptively up to 60 seconds
//! when idle or unchanged, and broadcasts updates only when the discovered set changes.

use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(target_os = "macos")]
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kingscode_protocol::{
    DiscoveredLocalServerInfo, LocalServerAgentAttribution, LocalServerTerminalAttribution,
    LocalServersListResult,
};
use parking_lot::Mutex;
#[cfg(target_os = "macos")]
use tokio::process::Command;
use tokio::sync::{Notify, broadcast};
#[cfg(target_os = "macos")]
use tracing::{debug, warn};

use crate::{DaemonState, now_ms};

/// KingsCode's own Vite dev UI port, never surfaced as a user dev server.
pub const KINGSCODE_DEV_UI_PORT: u16 = 5733;

const POLL_INTERVAL: Duration = Duration::from_secs(2);
const IDLE_NO_ROOTS_POLL_INTERVAL: Duration = Duration::from_secs(10);
const MAX_POLL_INTERVAL: Duration = Duration::from_secs(60);
// Discovery shells out to ps/lsof only on macOS; other platforms report no servers.
#[cfg(target_os = "macos")]
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound on PIDs passed in a single `lsof -p` argument to stay well within argv limits.
#[cfg(target_os = "macos")]
const LSOF_PID_BATCH_SIZE: usize = 200;
const MAX_ANCESTRY_DEPTH: usize = 64;

/// Manages on-demand polling and change broadcasts for discovered local dev servers.
pub struct LocalServerMonitor {
    subscribers: Arc<AtomicUsize>,
    wake: Arc<Notify>,
    tx: broadcast::Sender<LocalServersListResult>,
    latest: Arc<Mutex<LocalServersListResult>>,
}

impl Default for LocalServerMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalServerMonitor {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(32);
        let initial = LocalServersListResult {
            servers: Vec::new(),
            scanned_at_ms: now_ms(),
        };
        Self {
            subscribers: Arc::new(AtomicUsize::new(0)),
            wake: Arc::new(Notify::new()),
            tx,
            latest: Arc::new(Mutex::new(initial)),
        }
    }

    /// Registers a subscriber and wakes the background poller if it was idle.
    pub fn subscribe(&self) -> (LocalServerSubscription, LocalServersListResult) {
        let prev = self.subscribers.fetch_add(1, Ordering::SeqCst);
        let rx = self.tx.subscribe();
        if prev == 0 {
            self.wake.notify_one();
        }
        let snapshot = self.latest.lock().clone();
        (
            LocalServerSubscription {
                subscribers: Arc::clone(&self.subscribers),
                rx,
            },
            snapshot,
        )
    }

    /// Current active subscriber count (useful for diagnostics and tests).
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.load(Ordering::SeqCst)
    }

    /// Runs one immediate scan and publishes the updated snapshot if the server list changed.
    pub async fn poll_once(&self, state: &DaemonState) -> LocalServersListResult {
        let (snapshot, _, _) = self.poll_once_with_status(state).await;
        snapshot
    }

    async fn poll_once_with_status(
        &self,
        state: &DaemonState,
    ) -> (LocalServersListResult, bool, bool) {
        let (servers, has_roots) = scan_attributed_local_servers(state).await;
        let snapshot = LocalServersListResult {
            servers,
            scanned_at_ms: now_ms(),
        };
        let changed = {
            let mut guard = self.latest.lock();
            if guard.servers == snapshot.servers {
                false
            } else {
                *guard = snapshot.clone();
                true
            }
        };
        if changed {
            let _ = self.tx.send(snapshot.clone());
        }
        (snapshot, changed, has_roots)
    }
}

/// Computes the next local-server poll interval: resets to `POLL_INTERVAL` (2 s) after a
/// change, backs off aggressively (10 s -> 40 s -> 60 s) when no tracked process roots exist,
/// and otherwise doubles `current` up to `MAX_POLL_INTERVAL` (60 s).
pub(crate) fn next_poll_interval(current: Duration, changed: bool, has_roots: bool) -> Duration {
    if changed {
        POLL_INTERVAL
    } else if !has_roots {
        current
            .saturating_mul(4)
            .clamp(IDLE_NO_ROOTS_POLL_INTERVAL, MAX_POLL_INTERVAL)
    } else {
        current
            .saturating_mul(2)
            .clamp(POLL_INTERVAL, MAX_POLL_INTERVAL)
    }
}

/// RAII handle for a single client's local-server subscription; dropping decrements the count.
pub struct LocalServerSubscription {
    subscribers: Arc<AtomicUsize>,
    pub rx: broadcast::Receiver<LocalServersListResult>,
}

impl Drop for LocalServerSubscription {
    fn drop(&mut self) {
        let _ = self
            .subscribers
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
                Some(count.saturating_sub(1))
            });
    }
}

/// Spawns the on-demand local-server discovery loop. Sleeps with zero polling while idle.
pub fn spawn_local_server_poller(state: Arc<DaemonState>) {
    tokio::spawn(async move {
        let monitor = Arc::clone(&state.local_servers);
        let mut interval = POLL_INTERVAL;
        loop {
            if state.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            if monitor.subscribers.load(Ordering::SeqCst) == 0 {
                interval = POLL_INTERVAL;
                monitor.wake.notified().await;
                continue;
            }
            let (_, changed, has_roots) = monitor.poll_once_with_status(&state).await;
            if monitor.subscribers.load(Ordering::SeqCst) == 0 {
                // All consumers disconnected while the scan was in flight; skip arming a timer.
                interval = POLL_INTERVAL;
                continue;
            }
            interval = next_poll_interval(interval, changed, has_roots);
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = monitor.wake.notified() => {
                    interval = POLL_INTERVAL;
                }
            }
        }
    });
}

/// One raw listening TCP socket parsed from `lsof -nP -iTCP -sTCP:LISTEN -F pcn`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTcpListener {
    pub pid: u32,
    pub process_name: Option<String>,
    pub address: String,
    pub port: u16,
}

/// Parent and process-group link for a running OS process parsed from `ps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessLink {
    pub ppid: u32,
    pub pgid: u32,
}

/// Tracked KingsCode roots that own child processes eligible for local-server attribution.
#[derive(Debug, Default, Clone)]
pub struct AttributionRoots {
    /// PTY leader PID -> `(thread_id, terminal_id)`.
    pub pty_by_pid: HashMap<u32, (String, String)>,
    /// Agent leader PID -> `thread_id`.
    pub agent_by_leader_pid: HashMap<u32, String>,
    /// Agent process group ID -> `(leader_pid, thread_id)`.
    pub agent_by_pgid: HashMap<u32, (u32, String)>,
    /// Setup script / project action process group ID -> `thread_id`.
    pub setup_by_pgid: HashMap<u32, String>,
}

impl AttributionRoots {
    fn is_empty(&self) -> bool {
        self.pty_by_pid.is_empty()
            && self.agent_by_leader_pid.is_empty()
            && self.agent_by_pgid.is_empty()
            && self.setup_by_pgid.is_empty()
    }
}

/// Decodes `\xHH` escapes that `lsof -F c` emits for whitespace or non-ASCII bytes.
pub fn unescape_lsof_command(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        let Some(&byte) = bytes.get(idx) else {
            break;
        };
        if byte == b'\\'
            && bytes.get(idx + 1) == Some(&b'x')
            && let (Some(&h1), Some(&h2)) = (bytes.get(idx + 2), bytes.get(idx + 3))
            && let (Some(n1), Some(n2)) = (hex_nibble(h1), hex_nibble(h2))
        {
            out.push((n1 << 4) | n2);
            idx += 4;
            continue;
        }
        out.push(byte);
        idx += 1;
    }
    String::from_utf8_lossy(&out).trim().to_string()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Splits an `lsof` `n` field like `127.0.0.1:5173`, `[::1]:3000`, or `*:8080` into `(address, port)`.
fn parse_lsof_network_name(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip any trailing annotations (for example `127.0.0.1:3000 (LISTEN)`).
    let endpoint = match trimmed.split_whitespace().next() {
        Some(part) => part,
        None => return None,
    };
    let (host, port_str) = match endpoint.rsplit_once(':') {
        Some(parts) => parts,
        None => return None,
    };
    let port = match port_str.parse::<u16>() {
        Ok(port) if port > 0 => port,
        _ => return None,
    };
    let clean_host = host.trim();
    if clean_host.is_empty() {
        return None;
    }
    Some((clean_host.to_string(), port))
}

/// Parses the field-oriented output of `lsof -nP -iTCP -sTCP:LISTEN -F pcn`.
pub fn parse_lsof_tcp_listeners(stdout: &str) -> Vec<RawTcpListener> {
    let mut listeners = Vec::new();
    let mut current_pid: Option<u32> = None;
    let mut current_command: Option<String> = None;

    for line in stdout.lines() {
        let mut chars = line.chars();
        let Some(tag) = chars.next() else {
            continue;
        };
        let value = chars.as_str();
        match tag {
            'p' => {
                current_pid = value.trim().parse::<u32>().ok().filter(|pid| *pid > 0);
                current_command = None;
            }
            'c' => {
                let unescaped = unescape_lsof_command(value);
                current_command = if unescaped.is_empty() {
                    None
                } else {
                    Some(unescaped)
                };
            }
            'n' => {
                if let Some(pid) = current_pid
                    && let Some((address, port)) = parse_lsof_network_name(value)
                {
                    listeners.push(RawTcpListener {
                        pid,
                        process_name: current_command.clone(),
                        address,
                        port,
                    });
                }
            }
            _ => {}
        }
    }

    listeners
}

/// Parses `ps -ax -o pid=,ppid=,pgid=` output into a lookup map keyed by PID.
pub fn parse_ps_table(stdout: &str) -> HashMap<u32, ProcessLink> {
    let mut table = HashMap::new();
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid_str), Some(ppid_str), Some(pgid_str)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if let (Ok(pid), Ok(ppid), Ok(pgid)) = (
            pid_str.parse::<u32>(),
            ppid_str.parse::<u32>(),
            pgid_str.parse::<u32>(),
        ) && pid > 0
        {
            table.insert(pid, ProcessLink { ppid, pgid });
        }
    }
    table
}

/// Normalizes a listener's bind address to a locally reachable host, or `None` for non-local binds.
fn normalize_local_host(address: &str) -> Option<&'static str> {
    let lower = address.trim().to_ascii_lowercase();
    match lower.as_str() {
        "127.0.0.1" | "::1" | "[::1]" | "localhost" | "*" | "0.0.0.0" | "::" | "[::]" => {
            Some("localhost")
        }
        _ => None,
    }
}

enum AttributionMatch {
    Terminal {
        thread_id: String,
        terminal_id: String,
    },
    Agent {
        thread_id: String,
    },
    /// The agent CLI binary itself (not a child dev server) is listening on an internal port.
    AgentLeaderSelf,
}

fn attribute_pid(
    listener_pid: u32,
    ps_table: &HashMap<u32, ProcessLink>,
    roots: &AttributionRoots,
    daemon_pid: u32,
) -> Option<AttributionMatch> {
    if listener_pid == daemon_pid {
        return None;
    }

    // Never attribute an agent CLI binary's own internal IPC/RPC listening socket.
    if roots.agent_by_leader_pid.contains_key(&listener_pid) {
        return Some(AttributionMatch::AgentLeaderSelf);
    }

    let listener_pgid = ps_table.get(&listener_pid).map(|link| link.pgid);

    // 1. Walk parent chain up to daemon_pid / init, preferring PTY attribution over agent.
    let mut cursor = listener_pid;
    let mut visited = HashSet::new();
    for _ in 0..MAX_ANCESTRY_DEPTH {
        if cursor == 0 || cursor == daemon_pid || !visited.insert(cursor) {
            break;
        }
        if let Some((thread_id, terminal_id)) = roots.pty_by_pid.get(&cursor) {
            return Some(AttributionMatch::Terminal {
                thread_id: thread_id.clone(),
                terminal_id: terminal_id.clone(),
            });
        }
        if cursor != listener_pid
            && let Some(thread_id) = roots.agent_by_leader_pid.get(&cursor)
        {
            return Some(AttributionMatch::Agent {
                thread_id: thread_id.clone(),
            });
        }
        if let Some(thread_id) = roots.setup_by_pgid.get(&cursor) {
            return Some(AttributionMatch::Agent {
                thread_id: thread_id.clone(),
            });
        }
        let Some(link) = ps_table.get(&cursor) else {
            break;
        };
        if link.ppid <= 1 || link.ppid == cursor {
            break;
        }
        cursor = link.ppid;
    }

    // 2. Fallback to process-group attribution for reparented / double-forked children.
    if let Some(pgid) = listener_pgid {
        if let Some((thread_id, terminal_id)) = roots.pty_by_pid.get(&pgid) {
            return Some(AttributionMatch::Terminal {
                thread_id: thread_id.clone(),
                terminal_id: terminal_id.clone(),
            });
        }
        if let Some((leader_pid, thread_id)) = roots.agent_by_pgid.get(&pgid)
            && listener_pid != *leader_pid
        {
            return Some(AttributionMatch::Agent {
                thread_id: thread_id.clone(),
            });
        }
        if let Some(thread_id) = roots.setup_by_pgid.get(&pgid) {
            return Some(AttributionMatch::Agent {
                thread_id: thread_id.clone(),
            });
        }
    }

    None
}

/// Returns sorted, deduplicated PIDs belonging to KingsCode's tracked PTY, agent, or setup
/// process trees that are eligible to own a discovered local server.
///
/// Used to scope `lsof -p <pids>` exclusively to KingsCode's child processes rather than
/// inspecting every open socket on the host.
pub fn collect_candidate_pids(
    ps_table: &HashMap<u32, ProcessLink>,
    roots: &AttributionRoots,
    daemon_pid: u32,
) -> Vec<u32> {
    if roots.is_empty() {
        return Vec::new();
    }
    let mut candidate_set = HashSet::new();
    let mut consider = |pid: u32| {
        if pid == 0 || candidate_set.contains(&pid) {
            return;
        }
        if matches!(
            attribute_pid(pid, ps_table, roots, daemon_pid),
            Some(AttributionMatch::Terminal { .. } | AttributionMatch::Agent { .. })
        ) {
            candidate_set.insert(pid);
        }
    };

    for &pid in ps_table.keys() {
        consider(pid);
    }
    // Include tracked PTY and setup root PIDs even if `ps` was empty or raced a fresh spawn.
    for &pid in roots.pty_by_pid.keys() {
        consider(pid);
    }
    for &pid in roots.setup_by_pgid.keys() {
        consider(pid);
    }

    let mut pids: Vec<u32> = candidate_set.into_iter().collect();
    pids.sort_unstable();
    pids
}

/// Attributes, filters, deduplicates, and sorts listening TCP sockets into the wire contract shape.
pub fn attribute_listeners(
    listeners: &[RawTcpListener],
    ps_table: &HashMap<u32, ProcessLink>,
    roots: &AttributionRoots,
    excluded_ports: &HashSet<u16>,
    daemon_pid: u32,
) -> Vec<DiscoveredLocalServerInfo> {
    if roots.is_empty() {
        return Vec::new();
    }

    let mut by_port: BTreeMap<u16, DiscoveredLocalServerInfo> = BTreeMap::new();

    for listener in listeners {
        if excluded_ports.contains(&listener.port) {
            continue;
        }
        let Some(host) = normalize_local_host(&listener.address) else {
            continue;
        };
        let attribution = match attribute_pid(listener.pid, ps_table, roots, daemon_pid) {
            Some(AttributionMatch::Terminal {
                thread_id,
                terminal_id,
            }) => (
                Some(LocalServerTerminalAttribution {
                    thread_id,
                    terminal_id,
                }),
                None,
            ),
            Some(AttributionMatch::Agent { thread_id }) => {
                (None, Some(LocalServerAgentAttribution { thread_id }))
            }
            Some(AttributionMatch::AgentLeaderSelf) | None => continue,
        };

        let candidate = DiscoveredLocalServerInfo {
            host: host.to_string(),
            port: listener.port,
            url: format!("http://{host}:{}", listener.port),
            process_name: listener.process_name.clone(),
            pid: Some(listener.pid),
            terminal: attribution.0,
            agent: attribution.1,
        };

        // Deduplicate dual-stack (IPv4 + IPv6) listeners on the same port; prefer terminal attribution.
        let should_replace = match by_port.get(&listener.port) {
            None => true,
            Some(existing) => {
                (existing.terminal.is_none() && candidate.terminal.is_some())
                    || (existing.terminal.is_some() == candidate.terminal.is_some()
                        && candidate.pid < existing.pid)
            }
        };
        if should_replace {
            by_port.insert(listener.port, candidate);
        }
    }

    by_port.into_values().collect()
}

#[cfg(target_os = "macos")]
async fn run_command_with_timeout(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(COMMAND_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            debug!(program, error = %err, "local server discovery command failed");
            return None;
        }
        Err(_) => {
            warn!(program, "local server discovery command timed out");
            return None;
        }
    };
    // `lsof` exits 1 when no sockets match; still parse stdout if present.
    if output.stdout.is_empty() && !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn collect_attribution_roots(state: &DaemonState) -> AttributionRoots {
    let mut roots = AttributionRoots::default();

    for summary in state.pty_manager.list_summaries() {
        if let Some(pid) = summary.pid
            && pid > 0
        {
            roots
                .pty_by_pid
                .insert(pid, (summary.thread_id, summary.terminal_id));
        }
    }

    if let Ok(processes) = state.store.list_processes().await {
        for row in processes {
            if row.kind != "agent" {
                continue;
            }
            let Some(thread_id) = row.thread_id else {
                continue;
            };
            let Ok(leader_pid) = u32::try_from(row.leader_pid) else {
                continue;
            };
            if leader_pid > 0 {
                roots
                    .agent_by_leader_pid
                    .insert(leader_pid, thread_id.clone());
            }
            if let Ok(pgid) = u32::try_from(row.pgid)
                && pgid > 0
            {
                roots.agent_by_pgid.insert(pgid, (leader_pid, thread_id));
            }
        }
    }

    for (thread_id, pgid) in state.setup_runner.active_process_groups() {
        roots.setup_by_pgid.insert(pgid, thread_id);
    }

    roots
}

/// Formats a slice of PIDs as a comma-separated list for `lsof -p`.
#[cfg(any(target_os = "macos", test))]
fn format_pid_list(pids: &[u32]) -> String {
    let mut out = String::new();
    for (index, pid) in pids.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&pid.to_string());
    }
    out
}

async fn scan_attributed_local_servers(
    state: &DaemonState,
) -> (Vec<DiscoveredLocalServerInfo>, bool) {
    let roots = collect_attribution_roots(state).await;
    if roots.is_empty() {
        return (Vec::new(), false);
    }

    #[cfg(target_os = "macos")]
    {
        let daemon_pid = std::process::id();
        // Query the lightweight process table first so `lsof` only inspects KingsCode's own
        // tracked process trees instead of every process on the host.
        let ps_out = run_command_with_timeout("ps", &["-ax", "-o", "pid=,ppid=,pgid="]).await;
        let ps_table = match ps_out {
            Some(stdout) => parse_ps_table(&stdout),
            None => HashMap::new(),
        };
        let candidate_pids = collect_candidate_pids(&ps_table, &roots, daemon_pid);
        if candidate_pids.is_empty() {
            return (Vec::new(), true);
        }

        let mut listeners = Vec::new();
        for batch in candidate_pids.chunks(LSOF_PID_BATCH_SIZE) {
            let pid_arg = format_pid_list(batch);
            // `-a` ANDs `-p` with `-iTCP` so `lsof` only lists listening TCP sockets of our PIDs.
            if let Some(lsof_stdout) = run_command_with_timeout(
                "lsof",
                &[
                    "-a",
                    "-nP",
                    "-p",
                    &pid_arg,
                    "-iTCP",
                    "-sTCP:LISTEN",
                    "-F",
                    "pcn",
                ],
            )
            .await
            {
                listeners.extend(parse_lsof_tcp_listeners(&lsof_stdout));
            }
        }

        let mut excluded_ports = HashSet::new();
        excluded_ports.insert(KINGSCODE_DEV_UI_PORT);
        excluded_ports.insert(state.port);
        (
            attribute_listeners(&listeners, &ps_table, &roots, &excluded_ports, daemon_pid),
            true,
        )
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, roots);
        (Vec::new(), true)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        AttributionRoots, KINGSCODE_DEV_UI_PORT, ProcessLink, RawTcpListener, attribute_listeners,
        parse_lsof_tcp_listeners, parse_ps_table, unescape_lsof_command,
    };

    #[test]
    fn parses_macos_lsof_pcn_output_with_fd_lines_and_ipv6() {
        let sample = "\
p1234
cnode
f12
n127.0.0.1:5173
f13
n[::1]:5173
p2345
cPython\\x20Server
f5
n*:8000
p999
cbad
nnot-a-port
";
        let parsed = parse_lsof_tcp_listeners(sample);
        assert_eq!(
            parsed,
            vec![
                RawTcpListener {
                    pid: 1234,
                    process_name: Some("node".to_string()),
                    address: "127.0.0.1".to_string(),
                    port: 5173,
                },
                RawTcpListener {
                    pid: 1234,
                    process_name: Some("node".to_string()),
                    address: "[::1]".to_string(),
                    port: 5173,
                },
                RawTcpListener {
                    pid: 2345,
                    process_name: Some("Python Server".to_string()),
                    address: "*".to_string(),
                    port: 8000,
                },
            ]
        );
        assert_eq!(unescape_lsof_command(r"Next\x20Dev"), "Next Dev");
    }

    #[test]
    fn parses_ps_table_and_attributes_pty_agent_setup_descendants() {
        let ps_stdout = "\
  100     1   100
  200   100   200
  201   200   201
  202   201   201
  300   100   300
  301   300   300
  302   301   300
  400   100   400
  401     1   400
  500   100   500
  900     1   900
";
        let ps_table = parse_ps_table(ps_stdout);
        assert_eq!(
            ps_table.get(&202),
            Some(&ProcessLink {
                ppid: 201,
                pgid: 201,
            })
        );

        let mut roots = AttributionRoots::default();
        roots
            .pty_by_pid
            .insert(200, ("thread-pty".to_string(), "term-1".to_string()));
        roots
            .agent_by_leader_pid
            .insert(300, "thread-agent".to_string());
        roots
            .agent_by_pgid
            .insert(300, (300, "thread-agent".to_string()));
        roots.setup_by_pgid.insert(400, "thread-setup".to_string());

        let listeners = vec![
            // Daemon itself -> excluded
            RawTcpListener {
                pid: 100,
                process_name: Some("kingscode".to_string()),
                address: "127.0.0.1".to_string(),
                port: 49999,
            },
            // Unrelated daemon child (e.g. helper / MCP) -> excluded
            RawTcpListener {
                pid: 500,
                process_name: Some("helper".to_string()),
                address: "127.0.0.1".to_string(),
                port: 48888,
            },
            // Unrelated system process -> excluded
            RawTcpListener {
                pid: 900,
                process_name: Some("ControlCenter".to_string()),
                address: "*".to_string(),
                port: 7000,
            },
            // KingsCode dev UI port 5733 even if inside PTY -> excluded
            RawTcpListener {
                pid: 202,
                process_name: Some("vite".to_string()),
                address: "127.0.0.1".to_string(),
                port: KINGSCODE_DEV_UI_PORT,
            },
            // Dual-stack dev server inside PTY grandchild -> attributed once to terminal
            RawTcpListener {
                pid: 202,
                process_name: Some("node".to_string()),
                address: "127.0.0.1".to_string(),
                port: 5173,
            },
            RawTcpListener {
                pid: 202,
                process_name: Some("node".to_string()),
                address: "[::1]".to_string(),
                port: 5173,
            },
            // Agent leader CLI's own internal socket -> excluded
            RawTcpListener {
                pid: 300,
                process_name: Some("agy".to_string()),
                address: "127.0.0.1".to_string(),
                port: 50202,
            },
            // Dev server spawned by agent grandchild -> attributed to agent
            RawTcpListener {
                pid: 302,
                process_name: Some("next-server".to_string()),
                address: "0.0.0.0".to_string(),
                port: 3000,
            },
            // Reparented child sharing setup PGID -> attributed to setup thread
            RawTcpListener {
                pid: 401,
                process_name: Some("uvicorn".to_string()),
                address: "127.0.0.1".to_string(),
                port: 8000,
            },
            // Non-loopback specific IP -> excluded
            RawTcpListener {
                pid: 202,
                process_name: Some("node".to_string()),
                address: "192.168.1.20".to_string(),
                port: 4000,
            },
        ];

        let mut excluded = HashSet::new();
        excluded.insert(KINGSCODE_DEV_UI_PORT);
        excluded.insert(49999);

        let attributed = attribute_listeners(&listeners, &ps_table, &roots, &excluded, 100);
        assert_eq!(attributed.len(), 3);

        let first = match attributed.first() {
            Some(item) => item,
            None => panic!("expected first server"),
        };
        assert_eq!(first.port, 3000);
        assert_eq!(first.host, "localhost");
        assert_eq!(first.url, "http://localhost:3000");
        assert_eq!(first.terminal, None);
        assert_eq!(
            first.agent.as_ref().map(|a| a.thread_id.as_str()),
            Some("thread-agent")
        );

        let second = match attributed.get(1) {
            Some(item) => item,
            None => panic!("expected second server"),
        };
        assert_eq!(second.port, 5173);
        assert_eq!(
            second
                .terminal
                .as_ref()
                .map(|t| (t.thread_id.as_str(), t.terminal_id.as_str())),
            Some(("thread-pty", "term-1"))
        );
        assert_eq!(second.agent, None);

        let third = match attributed.get(2) {
            Some(item) => item,
            None => panic!("expected third server"),
        };
        assert_eq!(third.port, 8000);
        assert_eq!(
            third.agent.as_ref().map(|a| a.thread_id.as_str()),
            Some("thread-setup")
        );
    }

    #[test]
    fn empty_roots_yields_no_servers() {
        let listeners = vec![RawTcpListener {
            pid: 999,
            process_name: Some("node".to_string()),
            address: "127.0.0.1".to_string(),
            port: 3000,
        }];
        let attributed = attribute_listeners(
            &listeners,
            &HashMap::new(),
            &AttributionRoots::default(),
            &HashSet::new(),
            100,
        );
        assert!(attributed.is_empty());
    }

    #[test]
    fn subscriber_refcount_tracks_subscribe_and_drop() {
        let monitor = super::LocalServerMonitor::new();
        assert_eq!(monitor.subscriber_count(), 0);
        let (sub_one, _) = monitor.subscribe();
        assert_eq!(monitor.subscriber_count(), 1);
        let (sub_two, _) = monitor.subscribe();
        assert_eq!(monitor.subscriber_count(), 2);
        drop(sub_one);
        assert_eq!(monitor.subscriber_count(), 1);
        drop(sub_two);
        assert_eq!(monitor.subscriber_count(), 0);
    }

    #[test]
    fn next_poll_interval_backs_off_to_60s_and_resets_on_change() {
        use std::time::Duration;

        // With active roots: exponential backoff 2 -> 4 -> 8 -> 16 -> 32 -> 60 -> 60.
        let initial = Duration::from_secs(2);
        let after_one = super::next_poll_interval(initial, false, true);
        assert_eq!(after_one, Duration::from_secs(4));

        let after_two = super::next_poll_interval(after_one, false, true);
        assert_eq!(after_two, Duration::from_secs(8));

        let after_three = super::next_poll_interval(after_two, false, true);
        assert_eq!(after_three, Duration::from_secs(16));

        let after_four = super::next_poll_interval(after_three, false, true);
        assert_eq!(after_four, Duration::from_secs(32));

        let after_five = super::next_poll_interval(after_four, false, true);
        assert_eq!(after_five, Duration::from_secs(60));

        let after_six = super::next_poll_interval(after_five, false, true);
        assert_eq!(after_six, Duration::from_secs(60));

        // Change immediately resets to 2s even when roots dropped to empty.
        assert_eq!(
            super::next_poll_interval(after_six, true, false),
            Duration::from_secs(2)
        );
        assert_eq!(
            super::next_poll_interval(Duration::from_secs(0), false, true),
            Duration::from_secs(2)
        );

        // Without any tracked roots and no change: aggressive backoff 10 -> 40 -> 60.
        let idle_one = super::next_poll_interval(initial, false, false);
        assert_eq!(idle_one, Duration::from_secs(10));
        let idle_two = super::next_poll_interval(idle_one, false, false);
        assert_eq!(idle_two, Duration::from_secs(40));
        let idle_three = super::next_poll_interval(idle_two, false, false);
        assert_eq!(idle_three, Duration::from_secs(60));
    }

    #[test]
    fn collect_candidate_pids_scopes_to_tracked_descendants_and_excludes_leaders() {
        let ps_stdout = "\
  100     1   100
  200   100   200
  201   200   201
  202   201   201
  300   100   300
  301   300   300
  400   100   400
  401     1   400
  500   100   500
  900     1   900
";
        let ps_table = parse_ps_table(ps_stdout);
        let mut roots = AttributionRoots::default();
        roots
            .pty_by_pid
            .insert(200, ("thread-pty".to_string(), "term-1".to_string()));
        roots
            .agent_by_leader_pid
            .insert(300, "thread-agent".to_string());
        roots
            .agent_by_pgid
            .insert(300, (300, "thread-agent".to_string()));
        roots.setup_by_pgid.insert(400, "thread-setup".to_string());

        let pids = super::collect_candidate_pids(&ps_table, &roots, 100);
        // Includes PTY leader/descendants (200, 201, 202), agent descendant (301),
        // and setup leader/reparented child (400, 401); excludes daemon (100),
        // agent CLI leader itself (300), unrelated daemon child (500), and system process (900).
        assert_eq!(pids, vec![200, 201, 202, 301, 400, 401]);
        assert_eq!(super::format_pid_list(&pids), "200,201,202,301,400,401");

        // Agent leader with no children yields zero candidate PIDs so `lsof` is skipped entirely.
        let mut leader_only_roots = AttributionRoots::default();
        leader_only_roots
            .agent_by_leader_pid
            .insert(900, "thread-only".to_string());
        let leader_only_pids = super::collect_candidate_pids(&ps_table, &leader_only_roots, 100);
        assert!(leader_only_pids.is_empty());
    }
}
