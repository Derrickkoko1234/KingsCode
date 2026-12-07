//! Local dev-server discovery for the in-app browser preview (`local_servers.subscribe`).
//!
//! While at least one WebSocket client is subscribed, discovers listening TCP sockets scoped to
//! KingsCode's own tracked child process trees (PTY sessions, agent process groups, and
//! setup/action groups). On macOS, discovery uses `ps` and targeted `lsof -a -nP -p <pids> -iTCP
//! -sTCP:LISTEN -F pcftn` with bounded timeouts; on Linux, it reads `/proc` directly
//! (`/proc/<pid>/stat`, `/proc/<pid>/fd`, `/proc/net/tcp`, `/proc/net/tcp6`, and
//! `/proc/<pid>/comm`) without external binaries; other platforms report no servers. Polling backs
//! off adaptively up to 60 seconds when idle or unchanged, and broadcasts updates only when the
//! discovered set changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
#[cfg(any(target_os = "linux", test))]
use std::net::{Ipv4Addr, Ipv6Addr};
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
// Discovery shells out to ps/lsof on macOS and reads `/proc` directly on Linux; other platforms
// report no servers.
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
    /// Recent listener confirmations, so a page load's many proxied requests share one check.
    confirmed: Mutex<HashMap<SocketAddr, (u32, std::time::Instant)>>,
}

/// How long a listener confirmation is reused before the owning process is checked again.
const LISTENER_CONFIRMATION_TTL: Duration = Duration::from_secs(2);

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
            confirmed: Mutex::new(HashMap::new()),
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

    /// Confirms the discovered process still owns the pinned listener before a preview connects.
    pub(crate) async fn confirm_listener(&self, addr: SocketAddr) -> bool {
        let host = match addr.ip() {
            std::net::IpAddr::V4(ip) if ip == std::net::Ipv4Addr::LOCALHOST => "127.0.0.1",
            std::net::IpAddr::V6(ip) if ip == std::net::Ipv6Addr::LOCALHOST => "[::1]",
            _ => return false,
        };
        let pid = self
            .latest
            .lock()
            .servers
            .iter()
            .find(|server| server.port == addr.port() && server.host == host)
            .and_then(|server| server.pid);
        let Some(pid) = pid else {
            return false;
        };
        let now = std::time::Instant::now();
        if self
            .confirmed
            .lock()
            .get(&addr)
            .is_some_and(|&(confirmed_pid, at)| {
                confirmed_pid == pid && now.duration_since(at) < LISTENER_CONFIRMATION_TTL
            })
        {
            return true;
        }
        let owned = Self::listener_owned_by(addr, host, pid).await;
        let mut confirmed = self.confirmed.lock();
        confirmed.retain(|_, (_, at)| now.duration_since(*at) < LISTENER_CONFIRMATION_TTL);
        if owned {
            confirmed.insert(addr, (pid, now));
        } else {
            confirmed.remove(&addr);
        }
        owned
    }

    async fn listener_owned_by(addr: SocketAddr, host: &str, pid: u32) -> bool {
        // Use the cached attribution to inspect only this PID. The cache alone can outlive
        // the listener, especially when the discovery poller has no subscribers.
        #[cfg(target_os = "macos")]
        let listeners = read_lsof_tcp_listeners(&[pid]).await;
        #[cfg(target_os = "linux")]
        let listeners =
            match tokio::task::spawn_blocking(move || read_proc_tcp_listeners_for_pids(&[pid]))
                .await
            {
                Ok(listeners) => listeners,
                Err(_) => return false,
            };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let listeners: Vec<RawTcpListener> = Vec::new();
        listeners.iter().any(|listener| {
            listener.pid == pid
                && listener.port == addr.port()
                && normalize_local_host(&listener.address) == Some(host)
        })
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

/// One raw listening TCP socket parsed from `lsof` (macOS) or `/proc/net/tcp*` (Linux).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTcpListener {
    pub pid: u32,
    pub process_name: Option<String>,
    pub address: String,
    pub port: u16,
}

/// Parent and process-group link for a running OS process parsed from `ps` (macOS) or
/// `/proc/<pid>/stat` (Linux).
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

/// Parses the field-oriented output of `lsof -nP -iTCP -sTCP:LISTEN -F pcftn`.
pub fn parse_lsof_tcp_listeners(stdout: &str) -> Vec<RawTcpListener> {
    let mut listeners = Vec::new();
    let mut current_pid: Option<u32> = None;
    let mut current_command: Option<String> = None;
    let mut wildcard_address = None;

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
                wildcard_address = None;
            }
            'c' => {
                let unescaped = unescape_lsof_command(value);
                current_command = if unescaped.is_empty() {
                    None
                } else {
                    Some(unescaped)
                };
            }
            'f' => wildcard_address = None,
            't' => {
                wildcard_address = match value.trim() {
                    "IPv4" => Some("0.0.0.0"),
                    "IPv6" => Some("::"),
                    _ => None,
                };
            }
            'n' => {
                if let Some(pid) = current_pid
                    && let Some((address, port)) = parse_lsof_network_name(value)
                {
                    // lsof prints `*` for both families. Its file type identifies the socket
                    // so a wildcard listener never authorizes a connection in the other family.
                    let address = if address == "*" {
                        let Some(wildcard_address) = wildcard_address else {
                            continue;
                        };
                        wildcard_address.to_string()
                    } else {
                        address
                    };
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

/// One listening TCP socket row parsed from Linux `/proc/net/tcp` or `/proc/net/tcp6`.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcTcpListener {
    address: String,
    port: u16,
    inode: u64,
}

/// Parses one Linux `/proc/<pid>/stat` line into `(pid, ProcessLink)`.
///
/// Splits the `comm` field at the first `(` and the last `)` so process names containing spaces
/// or parentheses do not shift the following `state`, `ppid`, and `pgrp` fields.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat_line(content: &str) -> Option<(u32, ProcessLink)> {
    let trimmed = content.trim();
    let (pid_part, rest_after_open) = match trimmed.split_once('(') {
        Some(parts) => parts,
        None => return None,
    };
    let pid = match pid_part.trim().parse::<u32>() {
        Ok(pid) if pid > 0 => pid,
        _ => return None,
    };
    let (_, after_comm) = match rest_after_open.rsplit_once(')') {
        Some(parts) => parts,
        None => return None,
    };
    let mut fields = after_comm.split_whitespace();
    if fields.next().is_none() {
        return None;
    }
    let ppid = match fields.next() {
        Some(raw) => match raw.parse::<u32>() {
            Ok(val) => val,
            Err(_) => return None,
        },
        None => return None,
    };
    let pgid = match fields.next() {
        Some(raw) => match raw.parse::<u32>() {
            Ok(val) => val,
            Err(_) => return None,
        },
        None => return None,
    };
    Some((pid, ProcessLink { ppid, pgid }))
}

/// Extracts the socket inode number from a Linux `/proc/<pid>/fd/*` symlink target such as
/// `socket:[12345]`.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_fd_socket_inode(target: &str) -> Option<u64> {
    let rest = match target.trim().strip_prefix("socket:[") {
        Some(rest) => rest,
        None => return None,
    };
    let inode_str = match rest.strip_suffix(']') {
        Some(inode_str) => inode_str,
        None => return None,
    };
    match inode_str.parse::<u64>() {
        Ok(inode) if inode > 0 => Some(inode),
        _ => None,
    }
}

/// Decodes a Linux `/proc/net/tcp` or `/proc/net/tcp6` `HEXIP:HEXPORT` local address into
/// `(address, port)` using the textual address forms accepted by `normalize_local_host`.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_net_address(raw: &str) -> Option<(String, u16)> {
    let (hex_ip, hex_port) = match raw.split_once(':') {
        Some(parts) => parts,
        None => return None,
    };
    if hex_port.is_empty() || hex_port.len() > 4 || !hex_port.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let port = match u16::from_str_radix(hex_port, 16) {
        Ok(port) if port > 0 => port,
        _ => return None,
    };
    if !hex_ip.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let address = match hex_ip.len() {
        8 => {
            let word = match u32::from_str_radix(hex_ip, 16) {
                Ok(word) => word,
                Err(_) => return None,
            };
            Ipv4Addr::from(word.to_ne_bytes()).to_string()
        }
        32 => {
            let (w0, w1, w2, w3) = match (
                hex_ip.get(0..8),
                hex_ip.get(8..16),
                hex_ip.get(16..24),
                hex_ip.get(24..32),
            ) {
                (Some(w0), Some(w1), Some(w2), Some(w3)) => (w0, w1, w2, w3),
                _ => return None,
            };
            let (n0, n1, n2, n3) = match (
                u32::from_str_radix(w0, 16),
                u32::from_str_radix(w1, 16),
                u32::from_str_radix(w2, 16),
                u32::from_str_radix(w3, 16),
            ) {
                (Ok(n0), Ok(n1), Ok(n2), Ok(n3)) => (n0, n1, n2, n3),
                _ => return None,
            };
            let [b0, b1, b2, b3] = n0.to_ne_bytes();
            let [b4, b5, b6, b7] = n1.to_ne_bytes();
            let [b8, b9, b10, b11] = n2.to_ne_bytes();
            let [b12, b13, b14, b15] = n3.to_ne_bytes();
            let ipv6 = Ipv6Addr::from([
                b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15,
            ]);
            // Convert IPv4-mapped IPv6 addresses (e.g. `::ffff:127.0.0.1`) to IPv4 so
            // `normalize_local_host` accepts loopback and wildcard bindings.
            match ipv6.to_ipv4_mapped() {
                Some(ipv4) => ipv4.to_string(),
                None => ipv6.to_string(),
            }
        }
        _ => return None,
    };
    Some((address, port))
}

/// Parses Linux `/proc/net/tcp` or `/proc/net/tcp6` contents into listening sockets (`st == 0A`).
#[cfg(any(target_os = "linux", test))]
fn parse_proc_net_tcp(content: &str) -> Vec<ProcTcpListener> {
    let mut listeners = Vec::new();
    // Skip the header row (`sl local_address rem_address st ... inode`).
    for line in content.lines().skip(1) {
        let mut cols = line.split_whitespace();
        // Column 0: `sl` (e.g. `0:`).
        if cols.next().is_none() {
            continue;
        }
        // Column 1: `local_address` (`HEXIP:HEXPORT`).
        let local_addr = match cols.next() {
            Some(col) => col,
            None => continue,
        };
        // Column 2: `rem_address`.
        if cols.next().is_none() {
            continue;
        }
        // Column 3: `st` (`0A` == TCP_LISTEN).
        let state = match cols.next() {
            Some(col) => col,
            None => continue,
        };
        if !state.eq_ignore_ascii_case("0A") {
            continue;
        }
        // Skip columns 4..=8 (`tx_queue:rx_queue`, `tr:tm->when`, `retrnsmt`, `uid`, `timeout`)
        // to reach column 9 (`inode`).
        let inode_str = match cols.nth(5) {
            Some(col) => col,
            None => continue,
        };
        let inode = match inode_str.parse::<u64>() {
            Ok(inode) if inode > 0 => inode,
            _ => continue,
        };
        if let Some((address, port)) = parse_proc_net_address(local_addr) {
            listeners.push(ProcTcpListener {
                address,
                port,
                inode,
            });
        }
    }
    listeners
}

/// Normalizes a listener's bind address to a locally reachable host, or `None` for non-local binds.
fn normalize_local_host(address: &str) -> Option<&'static str> {
    let lower = address.trim().to_ascii_lowercase();
    match lower.as_str() {
        "127.0.0.1" | "0.0.0.0" => Some("127.0.0.1"),
        "::1" | "[::1]" | "::" | "[::]" => Some("[::1]"),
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

    let mut by_endpoint: BTreeMap<(u16, &str), DiscoveredLocalServerInfo> = BTreeMap::new();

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

        // The same port can belong to unrelated services across families. Keep both targets
        // and prefer terminal attribution when multiple processes own the same endpoint.
        let endpoint = (listener.port, host);
        let should_replace = match by_endpoint.get(&endpoint) {
            None => true,
            Some(existing) => {
                (existing.terminal.is_none() && candidate.terminal.is_some())
                    || (existing.terminal.is_some() == candidate.terminal.is_some()
                        && candidate.pid < existing.pid)
            }
        };
        if should_replace {
            by_endpoint.insert(endpoint, candidate);
        }
    }

    by_endpoint.into_values().collect()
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

#[cfg(target_os = "macos")]
async fn read_lsof_tcp_listeners(pids: &[u32]) -> Vec<RawTcpListener> {
    let pid_arg = format_pid_list(pids);
    // `-a` ANDs `-p` with `-iTCP` to list just the selected processes' TCP listeners.
    match run_command_with_timeout(
        "lsof",
        &[
            "-a",
            "-nP",
            "-p",
            &pid_arg,
            "-iTCP",
            "-sTCP:LISTEN",
            "-F",
            "pcftn",
        ],
    )
    .await
    {
        Some(stdout) => parse_lsof_tcp_listeners(&stdout),
        None => Vec::new(),
    }
}

/// Builds a PID -> `(ppid, pgid)` lookup table by reading `/proc/<pid>/stat` for every
/// numeric `/proc` entry, silently skipping vanished or unreadable processes.
#[cfg(target_os = "linux")]
fn read_proc_process_table() -> HashMap<u32, ProcessLink> {
    let mut table = HashMap::new();
    let entries = match std::fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(_) => return table,
    };
    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let file_name = entry.file_name();
        let pid_str = match file_name.to_str() {
            Some(name) => name,
            None => continue,
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let dir_pid = match pid_str.parse::<u32>() {
            Ok(pid) if pid > 0 => pid,
            _ => continue,
        };
        let stat_path = entry.path().join("stat");
        let content = match std::fs::read_to_string(stat_path) {
            Ok(content) => content,
            Err(_) => continue,
        };
        if let Some((stat_pid, link)) = parse_proc_stat_line(&content)
            && stat_pid == dir_pid
        {
            table.insert(stat_pid, link);
        }
    }
    table
}

/// Reads and trims `/proc/<pid>/comm`, returning `None` if unavailable or empty.
#[cfg(target_os = "linux")]
fn read_proc_comm(pid: u32) -> Option<String> {
    let raw = match std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        Ok(raw) => raw,
        Err(_) => return None,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Reads listening TCP sockets owned by `candidate_pids` directly from Linux `/proc`.
#[cfg(target_os = "linux")]
fn read_proc_tcp_listeners_for_pids(candidate_pids: &[u32]) -> Vec<RawTcpListener> {
    if candidate_pids.is_empty() {
        return Vec::new();
    }

    let mut inode_to_pids: HashMap<u64, Vec<u32>> = HashMap::new();
    for &pid in candidate_pids {
        let fd_dir = format!("/proc/{pid}/fd");
        let entries = match std::fs::read_dir(fd_dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry_result in entries {
            let entry = match entry_result {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let target = match std::fs::read_link(entry.path()) {
                Ok(target) => target,
                Err(_) => continue,
            };
            let target_str = match target.to_str() {
                Some(s) => s,
                None => continue,
            };
            if let Some(inode) = parse_proc_fd_socket_inode(target_str) {
                let owners = inode_to_pids.entry(inode).or_default();
                if !owners.contains(&pid) {
                    owners.push(pid);
                }
            }
        }
    }

    if inode_to_pids.is_empty() {
        return Vec::new();
    }

    let mut proc_listeners = Vec::new();
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            proc_listeners.extend(parse_proc_net_tcp(&content));
        }
    }

    // Cache `/proc/<pid>/comm` per matching PID so we only read it once per listener process.
    let mut comm_cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut listeners = Vec::new();
    for socket in proc_listeners {
        let owners = match inode_to_pids.get(&socket.inode) {
            Some(owners) => owners,
            None => continue,
        };
        for &pid in owners {
            let process_name = comm_cache
                .entry(pid)
                .or_insert_with(|| read_proc_comm(pid))
                .clone();
            listeners.push(RawTcpListener {
                pid,
                process_name,
                address: socket.address.clone(),
                port: socket.port,
            });
        }
    }

    listeners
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
            listeners.extend(read_lsof_tcp_listeners(batch).await);
        }

        let mut excluded_ports = HashSet::new();
        excluded_ports.insert(KINGSCODE_DEV_UI_PORT);
        excluded_ports.insert(state.port);
        (
            attribute_listeners(&listeners, &ps_table, &roots, &excluded_ports, daemon_pid),
            true,
        )
    }

    #[cfg(target_os = "linux")]
    {
        let daemon_pid = std::process::id();
        let mut excluded_ports = HashSet::new();
        excluded_ports.insert(KINGSCODE_DEV_UI_PORT);
        excluded_ports.insert(state.port);

        let servers = match tokio::task::spawn_blocking(move || {
            let ps_table = read_proc_process_table();
            let candidate_pids = collect_candidate_pids(&ps_table, &roots, daemon_pid);
            if candidate_pids.is_empty() {
                return Vec::new();
            }
            let listeners = read_proc_tcp_listeners_for_pids(&candidate_pids);
            attribute_listeners(&listeners, &ps_table, &roots, &excluded_ports, daemon_pid)
        })
        .await
        {
            Ok(servers) => servers,
            Err(_) => Vec::new(),
        };
        (servers, true)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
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
    fn parses_macos_lsof_output_with_both_wildcard_families() {
        let sample = "\
p1234
cnode
f12
tIPv4
n127.0.0.1:5173
f13
tIPv6
n[::1]:5173
p2345
cPython\\x20Server
f5
tIPv4
n*:8000
f6
tIPv6
n*:8000
f7
n*:9000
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
                    address: "0.0.0.0".to_string(),
                    port: 8000,
                },
                RawTcpListener {
                    pid: 2345,
                    process_name: Some("Python Server".to_string()),
                    address: "::".to_string(),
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
            // Listeners on both families inside a PTY grandchild -> distinct endpoints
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
        assert_eq!(attributed.len(), 4);

        let first = match attributed.first() {
            Some(item) => item,
            None => panic!("expected first server"),
        };
        assert_eq!(first.port, 3000);
        assert_eq!(first.host, "127.0.0.1");
        assert_eq!(first.url, "http://127.0.0.1:3000");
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
        assert_eq!(second.host, "127.0.0.1");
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
        assert_eq!(third.port, 5173);
        assert_eq!(third.host, "[::1]");
        assert_eq!(third.url, "http://[::1]:5173");
        assert_eq!(third.terminal, second.terminal);

        let fourth = match attributed.get(3) {
            Some(item) => item,
            None => panic!("expected fourth server"),
        };
        assert_eq!(fourth.port, 8000);
        assert_eq!(
            fourth.agent.as_ref().map(|a| a.thread_id.as_str()),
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

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn preview_listener_confirmation_rejects_stale_discovery() {
        let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => listener,
            Err(error) => panic!("bind preview listener: {error}"),
        };
        let addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(error) => panic!("read preview listener address: {error}"),
        };
        let monitor = super::LocalServerMonitor::new();
        monitor
            .latest
            .lock()
            .servers
            .push(kingscode_protocol::DiscoveredLocalServerInfo {
                host: addr.ip().to_string(),
                port: addr.port(),
                url: format!("http://{addr}"),
                process_name: None,
                pid: Some(std::process::id()),
                terminal: None,
                agent: None,
            });
        assert!(monitor.confirm_listener(addr).await);
        drop(listener);
        // A fresh confirmation is reused, so one page load doesn't rescan per request.
        assert!(monitor.confirm_listener(addr).await);
        // Once the confirmation ages out, the closed listener is rejected.
        monitor.confirmed.lock().clear();
        assert!(!monitor.confirm_listener(addr).await);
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

    #[test]
    fn parses_proc_stat_lines_including_spaces_and_parentheses() {
        assert_eq!(
            super::parse_proc_stat_line("1234 (node) S 100 1234 1234 0 -1 4194304 10 0 0 0\n"),
            Some((
                1234,
                ProcessLink {
                    ppid: 100,
                    pgid: 1234,
                }
            ))
        );
        assert_eq!(
            super::parse_proc_stat_line("1234 (my (weird) proc) S 1 1234 1234 0 -1 4194304"),
            Some((
                1234,
                ProcessLink {
                    ppid: 1,
                    pgid: 1234
                }
            ))
        );
        assert_eq!(
            super::parse_proc_stat_line("42 (a)b)) R 7 42 42"),
            Some((42, ProcessLink { ppid: 7, pgid: 42 }))
        );

        for malformed in [
            "",
            "1234 node S 1 1234 1234",
            "1234 (unclosed S 1 1234 1234",
            "abc (node) S 1 1234 1234",
            "0 (init) S 0 0 0",
            "1234 (node) S",
            "1234 (node) S 1",
            "1234 (node) S bad 1234",
            "1234 (node) S 1 bad",
        ] {
            assert_eq!(
                super::parse_proc_stat_line(malformed),
                None,
                "expected malformed stat line to fail: {malformed:?}"
            );
        }
    }

    #[test]
    fn parses_proc_net_tcp_and_tcp6_tables() {
        let tcp4 = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11111 1 0000000000000000 100 0 0 10 0
   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 22222 1 0000000000000000 100 0 0 10 0
   2: 0100007F:0BB8 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 33333 1 0000000000000000 20 4 30 10 -1
   3: 0100007F:0000 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 44444
   4: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 0
   5: ZZZZZZZZ:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 55555
   6: truncated 00000000:0000 0A
";
        let parsed4 = super::parse_proc_net_tcp(tcp4);
        assert_eq!(
            parsed4,
            vec![
                super::ProcTcpListener {
                    address: "127.0.0.1".to_string(),
                    port: 3000,
                    inode: 11111,
                },
                super::ProcTcpListener {
                    address: "0.0.0.0".to_string(),
                    port: 8080,
                    inode: 22222,
                },
            ]
        );

        let tcp6 = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1435 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 60001 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:0BB8 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 60002 1 0000000000000000 100 0 0 10 0
   2: 0000000000000000FFFF00000100007F:1F40 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 60003 1 0000000000000000 100 0 0 10 0
   3: 0000000000000000FFFF00001401A8C0:0FA0 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 60004 1 0000000000000000 100 0 0 10 0
   4: 00000000000000000000000001000000:1435 00000000000000000000000001000000:ABCD 06 00000000:00000000 00:00000000 00000000  1000        0 60005
   5: 0000000000000000:1435                 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 60006
";
        let parsed6 = super::parse_proc_net_tcp(tcp6);
        assert_eq!(
            parsed6,
            vec![
                super::ProcTcpListener {
                    address: "::1".to_string(),
                    port: 5173,
                    inode: 60001,
                },
                super::ProcTcpListener {
                    address: "::".to_string(),
                    port: 3000,
                    inode: 60002,
                },
                super::ProcTcpListener {
                    address: "127.0.0.1".to_string(),
                    port: 8000,
                    inode: 60003,
                },
                super::ProcTcpListener {
                    address: "192.168.1.20".to_string(),
                    port: 4000,
                    inode: 60004,
                },
            ]
        );

        // Verify the parsed loopback/wildcard addresses (including IPv4-mapped loopback) pass
        // `normalize_local_host` while non-local IPv4-mapped addresses are rejected.
        for addr in ["127.0.0.1", "0.0.0.0"] {
            assert_eq!(super::normalize_local_host(addr), Some("127.0.0.1"));
        }
        for addr in ["::1", "::"] {
            assert_eq!(super::normalize_local_host(addr), Some("[::1]"));
        }
        assert_eq!(super::normalize_local_host("192.168.1.20"), None);
    }

    #[test]
    fn parses_proc_fd_socket_inodes() {
        assert_eq!(
            super::parse_proc_fd_socket_inode("socket:[12345]"),
            Some(12345)
        );
        assert_eq!(super::parse_proc_fd_socket_inode("pipe:[1]"), None);
        assert_eq!(super::parse_proc_fd_socket_inode("/dev/null"), None);
        assert_eq!(
            super::parse_proc_fd_socket_inode("anon_inode:[eventpoll]"),
            None
        );
        assert_eq!(super::parse_proc_fd_socket_inode("socket:[0]"), None);
        assert_eq!(super::parse_proc_fd_socket_inode("socket:[abc]"), None);
        assert_eq!(super::parse_proc_fd_socket_inode("socket:[12345"), None);
        assert_eq!(super::parse_proc_fd_socket_inode(""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_proc_reader_discovers_bound_loopback_listener() {
        let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => listener,
            Err(err) => panic!("failed to bind ephemeral loopback listener: {err}"),
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => panic!("failed to read bound listener address: {err}"),
        };
        let self_pid = std::process::id();
        let table = super::read_proc_process_table();
        assert!(
            table.contains_key(&self_pid),
            "expected /proc process table to contain current test pid {self_pid}"
        );
        let discovered = super::read_proc_tcp_listeners_for_pids(&[self_pid]);
        // Keep the listener alive until after `/proc` has been scanned.
        drop(listener);

        assert!(
            discovered.iter().any(|entry| {
                entry.pid == self_pid && entry.address == "127.0.0.1" && entry.port == port
            }),
            "expected Linux /proc reader to find 127.0.0.1:{port} for pid {self_pid}, got {discovered:?}"
        );
    }
}
