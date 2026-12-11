# Serverless Multi-System Remote Control for KingsCode

Status: **plan, nothing built**. This file is a private planning note and is gitignored.

KingsCode remote control lets a user connect **multiple machines** (laptops, desktops, Linux servers, Mac minis, GPU boxes, cloud VMs) into a single workspace, work across all of them simultaneously from desktop or mobile/browser, preview remote dev servers locally, and let agents on one machine collaborate with agents on another—**with zero KingsCode-hosted servers**.

## Design Principles & Non-Goals

- **100% serverless (zero KingsCode infrastructure):** No hosted cloud relay, no user-account backend, no Clerk, no paid proxy bandwidth. Every connection is direct (Loopback, SSH, Tailscale/Headscale/WireGuard, LAN, or user-owned HTTPS reverse proxy / BYO tunnel). Release binaries for zero-touch installs are fetched from GitHub Releases (already used for desktop updates).
- **Execution stays on the host:** Agents (`claude`, `codex`, `opencode`, `agy`, etc.), Git repos, worktrees, PTYs, SQLite (`kingscode.db`), and provider credentials never leave the machine running `kingscode-daemon`. Clients are thin remote control surfaces.
- **Single Rust binary advantage:** Unlike Node/Bun-based tools, `kingscode-daemon` compiles to a single self-contained native binary—remote Linux/macOS boxes need zero language runtimes.
- **Explicit non-goals for this plan:**
  - KingsCode-hosted cloud relay / discovery service (can be added later as an optional add-on, not required).
  - Native iOS/Android apps and APNs/FCM push notifications (covered for now by the daemon-served responsive Web/PWA UI).
  - Public unauthenticated guest share links (`guestShare.*`).

---

## 1. What Already Exists in KingsCode

KingsCode's frontend and shared TypeScript packages were forked from T3 Code, so ~60% of the multi-environment UI, state management, and wire contracts are already in the tree—currently gated behind `KINGSCODE_SUPPORTS.remoteAccess = false`.

### 1.1 Existing Frontend & Contracts (Ready to Wire)

| Piece | Location | Current State |
| --- | --- | --- |
| Feature flag | `apps/web/src/kingsCodeFeatures.ts:74` | `remoteAccess: false` |
| Multi-environment connection runtime | `packages/client-runtime/src/connection/{model,registry,supervisor,resolver,routes,catalog,onboarding,diagnosis}.ts` | Complete Effect runtime supporting N concurrent `EnvironmentId` sessions, `PrimaryConnectionTarget`, `BearerConnectionTarget`, `SshConnectionTarget`, multi-route failover |
| Platform connection source | `apps/web/src/connection/platform.ts:487-865` | Already handles primary, secondary desktop-local, and SSH target registration |
| Auth & scope contracts | `packages/contracts/src/auth.ts`, `packages/contracts/src/environmentHttp.ts:590-674` | Full scope enum, session/pairing/ticket/client-revocation HTTP API definitions |
| Peer link contracts | `packages/contracts/src/peerLink.ts` | `PeerLink`, `PeerLinkCreateInput`, `/api/links/thread/{stream,history,item}` |
| Remote exposure contracts | `packages/contracts/src/remoteAccess.ts` | `AdvertisedEndpoint` (`loopback`, `lan`, `private-network`, `public`) |
| Connection & pairing UI | `apps/web/src/components/settings/{ConnectionsSettings,AddEnvironmentDialog,AuthorizedClientsSettings,EnvironmentsMap,EnvironmentRoutesList,LinkedEnvironmentsSettings,SavedEnvironmentRows}.tsx` | Built, hidden by `remoteAccess: false` |
| SSH password prompt UI | `apps/web/src/components/desktop/SshPasswordPromptDialog.tsx` | Built, bridge events stubbed |
| Routes | `apps/web/src/routes/{pair,connect,_chat.settings.connections,_chat.$environmentId.$threadId,_chat.linked.$viaEnvironmentId.$linkedEnvironmentId.$linkedThreadId}.tsx` | Built, all thread routes already keyed by `$environmentId` |
| DesktopBridge SSH/Exposure stubs | `apps/web/src/bridge/installTauriDesktopBridge.ts:500-562` | Stubbed (`discoverSshHosts`, `ensureSshEnvironment`, `setTailscaleServeEnabled`, `getAdvertisedEndpoints`, etc.) |
| Unsupported RPC stubs | `apps/web/src/client/kingsCodeUnsupported.ts:182-199, 284-296` | `subscribeAuthAccess` and `peerLinks.*` return empty/unavailable |

### 1.2 Existing Rust Daemon Strengths

| Piece | Location | Why It Helps Remote Control |
| --- | --- | --- |
| Axum HTTP + WS server | `crates/daemon/src/lib.rs`, `ws.rs`, `http.rs` | Already decoupled from Tauri; proven headless by `crates/daemon/src/bin/kingscode_daemon_test.rs` |
| Environment descriptor | `crates/daemon/src/http.rs:238-263` | Already serves `GET /.well-known/t3/environment` |
| Sequenced durable events + resync | `crates/core/src/store.rs`, `bus.rs`, `ws.rs` | `thread.subscribe(afterSeq)` + `InFlightSnapshot` handles WAN drops/reconnects cleanly |
| Binary PTY streaming with backpressure | `crates/daemon/src/ws.rs:155-187`, `crates/pty/src/manager.rs` | Credit-paced (`pty.credit`) binary frames won't choke high-latency mobile/WAN sockets |
| Range blobs & capability asset URLs | `crates/daemon/src/http.rs:284-584` | `<img src>` and large uploads already work with short-lived capability tokens |
| Streamable HTTP `/mcp` server | `crates/daemon/src/mcp/` | Already supports per-session bearer-authenticated MCP tool calls |

### 1.3 Current Single-Instance Bottlenecks to Remove

1. **Hardcoded environment ID:** `crates/daemon/src/lib.rs:191` returns `"kingscode-local"` and `apps/web/src/client/kingsCodeAdapter.ts:510` hardcodes `KINGSCODE_ENVIRONMENT_ID = "kingscode-local"`.
2. **Global singleton WS client:** `apps/web/src/client/daemonBootstrap.ts:7` holds one `activeBootstrap`, `apps/web/src/client/daemonClient.ts:808` exports one singleton `KingsCodeDaemonClient`, and `createKingsCodeRpcSessionLayer` (`apps/web/src/client/kingsCodeAdapter.ts:6320-6328`) ignores the `PreparedConnection` passed to `connect()`.
3. **Single ephemeral auth token:** `crates/daemon/src/auth.rs` only verifies one per-launch `LaunchToken` with no persisted clients, pairing codes, scopes, or revocation.
4. **Loopback-only middleware & listener:** `apps/desktop/src-tauri/src/lib.rs:1423` binds `127.0.0.1:0` and `crates/daemon/src/middleware.rs:38-46, 107-120` rejects any `Host != 127.0.0.1:<port>` and any non-desktop `Origin`.
5. **Tauri IPC leaks for remote operations:** `WS_METHODS.filesystemBrowse` (`apps/web/src/client/kingsCodeAdapter.ts:10752-10765`) calls `invoke("filesystem_browse")` on the local desktop instead of the target daemon; `shellOpenInEditor` (`:10250-10262`) calls local `invoke("open_in_editor")`.
6. **Strict Tauri CSP:** `apps/desktop/src-tauri/tauri.conf.json:15` restricts `connect-src`, `img-src`, and `media-src` strictly to `127.0.0.1:*`.
7. **macOS-only dev-server discovery:** `crates/daemon/src/local_servers.rs:35` only discovers listening dev servers on macOS (`ps`/`lsof`); Linux servers currently report an empty list.
8. **Deep link scheme mismatch:** Shared pairing helpers still format `t3code://` links whereas desktop registers `kingscode://` (`docs/feature-restoration.md:114`).

---

## 2. How T3 Code, Orca, and Synara Compare (What KingsCode Adopts)

| Capability | T3 Code | Orca | Synara | KingsCode (Serverless Design) |
| --- | --- | --- | --- | --- |
| Multi-machine client | `EnvironmentRegistry` + multi-route failover | Desktop + mobile per-host | Single remote host URL | **Adopt T3's** `EnvironmentRegistry` (already in tree) |
| Remote server setup | SSH auto-bootstrap + CLI `t3 up` | `orca serve` + `orca pair` | `--host` + `--port` + `--auth-token` | **Combine T3's** zero-touch SSH bootstrap + **Orca's** `kingscode serve` / `pair` / `service install` CLI |
| Off-LAN without cloud relay | Tailscale Serve + SSH | Tailscale / SSH | Tailscale IP + bearer token | **Tailscale Serve (auto HTTPS/WSS)** + **SSH** + **LAN / BYO reverse proxy** |
| Phone / browser UI | Hosted web app + Expo mobile | Native iOS/Android app | Built web bundle served by server | **Adopt Synara's** daemon-served `apps/web/dist` PWA over HTTPS (zero web hosting needed) |
| Cloud relay | `relay.t3.codes` + Clerk + `cloudflared` | `orca/cloud` E2EE WS cells | None | **Omitted** (0 servers to operate) |
| Cross-machine agent work | Peer Links (`/mcp` + `/api/links/thread/*`) | None | None | **Adopt T3's** Peer Links directly over LAN/Tailscale/SSH |
| Remote previews | Preview tunnel / port forward | None | Browser preview | **SSH ControlMaster `-L` forward** (SSH hosts) + **authenticated daemon HTTP/WS preview proxy** (Tailscale/LAN/PWA) |

---

## 3. Target Architecture (100% Serverless Multi-System Topology)

```
┌────────────────────────────────────────────────────────────────────────────┐
│  KingsCode Client (Tauri Desktop App  OR  Browser/Phone PWA via Daemon)    │
│  EnvironmentRegistry: 1..N concurrent PreparedConnections                  │
│   ├─ Local:    KingsCodeDaemonClient -> ws://127.0.0.1:<port>/ws           │
│   ├─ SSH Box:  KingsCodeDaemonClient -> ws://127.0.0.1:<ssh_fwd>/ws        │
│   ├─ Tailnet:  KingsCodeDaemonClient -> wss://gpu-box.tailnet.ts.net/ws    │
│   └─ Office:   KingsCodeDaemonClient -> wss://mac-studio.tailnet.ts.net/ws │
└──────┬─────────────────────┬──────────────────────────┬────────────────────┘
       │ loopback            │ SSH -L (zero-touch)      │ Tailscale Serve HTTPS/WSS
       ▼                     ▼                          ▼
┌─────────────────┐   ┌───────────────────────┐   ┌──────────────────────────┐
│ Laptop (Local)  │   │ Linux Dev VM          │   │ Home GPU / Mac Studio    │
│ Embedded Daemon │   │ kingscode serve       │   │ kingscode serve / Desktop│
│ env: uuid-A     │   │ env: uuid-B           │   │ env: uuid-C              │
│ Agents/Git/PTY  │   │ Agents/Git/PTY        │   │ Agents/Git/PTY           │
│                 │   │ Preview dev: :3000    │   │ Serves PWA at https://.. │
└────────┬────────┘   └──────────▲────────────┘   └────────────▲─────────────┘
         │                       │                             │
         └─────── Optional Direct Peer Link (/mcp + /api/links/thread/*) ─────┘
```

### How Each Connection Path Works End-to-End

1. **Local Desktop (Primary):** Tauri starts embedded `kingscode-daemon` on `127.0.0.1:0` with its per-launch `LaunchToken` (unchanged security for single-machine users; remote access is strictly opt-in).
2. **Zero-Touch SSH Server:** Tauri connects over the user's `ssh` binary, installs/updates the static Rust `kingscode-daemon` binary from GitHub Releases into `~/.kingscode/bin/`, starts it detached on remote `127.0.0.1`, reads a one-time bootstrap credential over SSH stdout, and opens an SSH local port forward. No open ports, no Tailscale, no cloud.
3. **Tailscale / LAN / Reverse Proxy Server:** Remote machine runs `kingscode serve` (or KingsCode Desktop with Sharing enabled). Enabling Tailscale Serve (`tailscale serve --bg http://127.0.0.1:<port>`) exposes `https://<machine>.<tailnet>.ts.net` with valid Let's Encrypt TLS—meaning both desktop apps and **phones/browsers** can connect over `wss://` without mixed-content errors.
4. **Browser / Phone PWA:** Visiting `https://<machine>.<tailnet>.ts.net` serves `apps/web/dist` straight from that daemon, prompts once for a pairing code (or opens a `https://<host>/pair?code=...` QR URL), sets an `HttpOnly; Secure; SameSite=Lax` session cookie, and unlocks the full KingsCode UI—which can also connect to the user's *other* Tailscale/HTTPS machines from the same browser session.

---

## 4. Persistent Identity, Auth, Pairing & Security Model

All Rust code in this plan must follow workspace lint rules (`unwrap_used`, `expect_used`, `question_mark_used`, `indexing_slicing` are `deny` in `Cargo.toml` — handle every `Option`/`Result` with `match` or `if let`).

### 4.1 SQLite Migration (`crates/core/migrations/0029_remote_control.sql`)

```sql
-- Stable per-daemon identity & exposure preferences (singleton row id = 1)
CREATE TABLE environment_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    environment_id TEXT NOT NULL,           -- UUID v4, generated once on first boot
    label TEXT NOT NULL,                    -- Defaults to hostname (editable in Settings)
    machine_kind TEXT NOT NULL,             -- 'desktop' | 'server'
    exposure_mode TEXT NOT NULL DEFAULT 'local-only', -- 'local-only' | 'lan' | 'tailscale' | 'remote-reachable'
    bind_host TEXT NOT NULL DEFAULT '127.0.0.1',
    bind_port INTEGER NOT NULL DEFAULT 0,   -- 0 = ephemeral (desktop), e.g. 3773 for headless
    tailscale_serve_enabled INTEGER NOT NULL DEFAULT 0,
    allowed_origins_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

-- One-time or bounded-use pairing codes / links
CREATE TABLE auth_pairing_tokens (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,        -- SHA-256 hex of raw pairing secret
    label TEXT NOT NULL,
    scopes_json TEXT NOT NULL,              -- JSON array of AuthScope strings
    client_kind TEXT NOT NULL DEFAULT 'client', -- 'client' | 'peer_link' | 'mcp_agent'
    max_uses INTEGER NOT NULL DEFAULT 1,
    use_count INTEGER NOT NULL DEFAULT 0,
    expires_at_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

-- Persisted paired remote clients (desktops, browsers, phones, peer daemons)
CREATE TABLE auth_clients (
    id TEXT PRIMARY KEY,                    -- AuthSessionId
    label TEXT NOT NULL,
    client_surface TEXT NOT NULL,           -- 'desktop' | 'web' | 'mobile-web' | 'cli' | 'peer'
    token_hash TEXT NOT NULL UNIQUE,        -- SHA-256 hex of 256-bit bearer/cookie secret
    scopes_json TEXT NOT NULL,              -- Granted AuthScope[]
    peer_environment_id TEXT,               -- Set when client_surface = 'peer'
    mcp_access_json TEXT,                   -- Optional AuthMcpClientAccess restrictions
    created_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER,
    expires_at_ms INTEGER,                  -- NULL = until revoked
    revoked_at_ms INTEGER
);
```

Ephemeral **WebSocket tickets** (`POST /api/auth/websocket-ticket`, 30s TTL, single-use, bound to `auth_client.id` + `use`) live in an in-memory `Mutex<HashMap<String, WsTicket>>` on `DaemonState` (same pattern as `upload_tokens` and `asset_tokens` in `crates/daemon/src/http.rs:24-46`), swept periodically so they never persist to disk.

### 4.2 Environment Descriptor (`GET /.well-known/t3/environment`)

Update `environment_descriptor_handler` (`crates/daemon/src/http.rs:238-263`) to return persisted identity rather than hardcoded values:
- `environmentId`: persisted UUID from `environment_meta`
- `label`: user-configured label (defaulting to OS hostname, e.g. `MacBook Pro` or `dev-gpu-01`)
- `platform.machine`: `"desktop"` (Tauri) or `"server"` (headless CLI)
- `capabilities`: advertise `connectionProbe: true`, `threadStop: true`, `remoteControl: true`, `peerLinks: true`, `previewProxy: true`
- Intentionally remains unauthenticated (contains no secrets, repos, or user data) so `fetchRemoteEnvironmentDescriptor` can verify identity before pairing.

### 4.3 HTTP Auth Endpoints (`crates/daemon/src/auth_http.rs`)

Implement the subset of `packages/contracts/src/environmentHttp.ts:590-674` needed for serverless remote control:

| Endpoint | Auth Required | Purpose |
| --- | --- | --- |
| `GET /.well-known/t3/environment` | None | Machine ID, label, platform, protocol version |
| `GET /api/auth/session` | Optional (Bearer or Cookie) | Returns `{ authenticated, sessionId, scopes, permissions, authPolicy }` |
| `POST /oauth/token` | Pairing code in body | Exchanges one-time pairing code (or SSH bootstrap token) for a persistent `access_token` (`Bearer`) + `auth_clients` record |
| `POST /api/auth/browser-session` | Pairing code or Bearer | Exchanges pairing code for `HttpOnly; SameSite=Lax; Secure` (when HTTPS) browser session cookie for daemon-served PWA |
| `POST /api/auth/logout` | Cookie / Bearer | Clears cookie and revokes current session |
| `POST /api/auth/websocket-ticket` | Bearer or Cookie | Mints single-use 30s WS ticket for browser clients so cookies/tokens don't need custom WS headers |
| `POST /api/auth/pairing-token` | `access:write` | Creates a new pairing token/link (`label`, `scopes`, `ttlMs`, `clientKind`) and returns raw code once |
| `POST /api/auth/pairing-links/revoke` | `access:write` | Revokes an active pairing link |
| `POST /api/auth/clients/revoke` | `access:write` | Revokes a paired client and immediately drops its live WebSocket connections |
| `POST /api/auth/clients/revoke-others` | `access:write` | Revokes every paired client except caller (and local desktop `LaunchToken`) |

### 4.4 Scoped Authorization & WebSocket Enforcement

- Introduce `AuthContext` on every HTTP request and WebSocket connection:
  - **Local desktop `LaunchToken`** → implicit full owner scopes (all `AuthEnvironmentScope` values).
  - **Paired client Bearer / Cookie / WS ticket** → exact `scopes` stored on `auth_clients` (checked live against `revoked_at_ms`).
- Store active WS disconnect senders keyed by `auth_client_id` in `DaemonState` so `clients/revoke` immediately closes open sockets for a revoked device.
- Enforce required scopes at RPC dispatch (`crates/daemon/src/ws.rs`) matching `packages/contracts/src/auth.ts`:
  - Read queries / thread subscriptions → `orchestration:read`
  - Send message / create thread / approvals / bots / workflows → `orchestration:operate`
  - PTY read / write → `terminal:read` / `terminal:operate`
  - Workspace FS read / write → `filesystem:read` / `filesystem:write`
  - Git mutations / PR actions → `source-control:write`
  - Provider/settings/secrets management → `providers:manage` / `settings:write`
  - Creating/revoking pairing codes, clients, peer links → `access:read` / `access:write`
- Wire `subscribeAuthAccess` WS stream so `AuthorizedClientsSettings.tsx` and `ConnectionsSettings.tsx` stay live-updated as clients pair, connect, or get revoked.

### 4.5 Exposure Modes & Middleware Hardening (`crates/daemon/src/middleware.rs`)

Replace the single `expected_host == "127.0.0.1:<port>"` check with an explicit `ExposurePolicy`:

| Mode | Bind Address | Allowed `Host` Headers | Origin / Browser Rules |
| --- | --- | --- | --- |
| `local-only` (default on desktop) | `127.0.0.1:<port>` | Exact `127.0.0.1:<port>` (or `localhost:<port>`) | Existing strict Tauri/dev Origin allowlist |
| `tailscale` | `127.0.0.1:<port>` (fronted by `tailscale serve`) | Loopback + detected `<node>.<tailnet>.ts.net` | Same-origin HTTPS (`https://<node>.ts.net`) + Tauri origins + user allowlist |
| `lan` | `0.0.0.0:<port>` or chosen interface IP | Loopback + machine's LAN IPs / mDNS `.local` | Tauri origins + same-origin + explicit user allowlist; **warning shown** if plain HTTP |
| `remote-reachable` (behind Caddy/Nginx/BYO tunnel) | `127.0.0.1:<port>` (or configured bind) | Loopback + configured public hostname(s) (`--public-host`) | Same-origin `https://<public-host>` + Tauri origins + explicit user allowlist |

Security invariants (never relaxed):
- **Never** accept `Origin: null` or wildcard `*` CORS with credentials.
- **Never** expose `/mcp` to browser requests (`Origin` header present → always `403`).
- **Never** allow unauthenticated WS or API access when off loopback; `auth_pairing_tokens` exchanges are rate-limited (e.g. max 10 attempts / minute per IP with exponential lockout) to prevent brute-forcing short pairing codes.
- Changing exposure mode off `local-only` requires explicit user action (`access:write` or CLI flag).

---

## 5. Decoupling Frontend & Single-Instance Assumptions

### 5.1 Per-Environment `KingsCodeDaemonClient` (`apps/web/src/client/`)

Today `createKingsCodeRpcSessionLayer` (`apps/web/src/client/kingsCodeAdapter.ts:6320-6328`) calls `getKingsCodeDaemonClient()` (a global singleton) and ignores its `connection: PreparedConnection` parameter.

Refactor plan:
1. Make `KingsCodeDaemonClient` accept an explicit `DaemonConnectionConfig`:
   ```ts
   export interface DaemonConnectionConfig {
     readonly environmentId: EnvironmentId;
     readonly httpBaseUrl: string;
     readonly wsUrl: string;
     readonly getAuthHeader: () => Promise<string | null>; // Bearer token, or null when using HttpOnly cookie
     readonly getWsAuthToken: () => Promise<string>;       // LaunchToken, Bearer token, or fetched /api/auth/websocket-ticket
   }
   ```
2. Keep a `Map<EnvironmentId, KingsCodeDaemonClient>` registry (or instantiate one client per `RpcSessionFactory.connect(connection)` lifetime, tearing it down in the Effect finalizer—which already exists at `kingsCodeAdapter.ts:6371-6379`!).
3. Remove all hardcoded `KINGSCODE_ENVIRONMENT_ID` references:
   - In `apps/web/src/connection/platform.ts:490-500`, fetch `/.well-known/t3/environment` from the local daemon on startup so even the primary local environment uses its real persisted UUID (`descriptor.environmentId`) and label.
   - Pass `connection.environmentId` through `kingsCodeAdapter.ts` so every emitted project, thread, terminal, notification, and `ScopedThreadRef` tags the right host.
4. Scope HTTP helpers (`kingsCodeHistoryHttp.ts`, attachment upload, blob/asset URL construction) by `environmentId` → target `httpBaseUrl` + target auth header instead of reading the global `getKingsCodeDaemonBootstrap()`.

### 5.2 Fixing Local Tauri IPC Leaks

Audit every `window.__TAURI__` / `invoke(...)` call inside `apps/web/src/client/kingsCodeAdapter.ts`:
- **`WS_METHODS.filesystemBrowse` (`kingsCodeAdapter.ts:10752-10765`):** Add a real daemon RPC `filesystem.browse` (confined safely to user home/root browsing with `access` / `filesystem:read` scope, matching `apps/desktop/src-tauri/src/local_fs.rs:97+` behavior) and route `WS_METHODS.filesystemBrowse` to the target daemon for **all** environments. That makes "Add project" browse folders natively on remote Linux/macOS servers.
- **Native OS Folder Picker (`pickFolder`):** Only offer the OS native file dialog when the active environment is the local desktop machine; on remote environments, open the daemon-backed folder browser UI directly.
- **`shellOpenInEditor` (`kingsCodeAdapter.ts:10250-10262`):** When `environmentId` is local, invoke Tauri `open_in_editor`. When remote:
  - If connected via SSH, support launching VS Code / Cursor via `vscode://vscode-remote/ssh-remote+<sshHost>/<remotePath>` (or `cursor://...`) when configured, plus "Copy remote path".
  - Otherwise disable local-editor launch cleanly with a tooltip rather than trying to open a remote Linux path on a local Mac.
- **Native notifications (`nativeNotifications.ts`):** Already carry `environmentId` (`docs/desktop-updates.md:74-84`); verify clicking a notification from a remote machine routes to `#/<environmentId>/<threadId>` and switches active environment.

### 5.3 Tauri CSP, Deep Links & Feature Flags

- **CSP (`apps/desktop/src-tauri/tauri.conf.json:15`):** Broaden `connect-src`, `img-src`, and `media-src` to allow `https: wss:` (and `http: ws:` for LAN/Tailscale IPv4/private hosts if LAN mode is enabled, or proxy LAN media through loopback) while keeping `script-src`, `object-src 'none'`, `frame-src 'none'`, and `base-uri 'none'` strict.
- **Deep links:** Update `packages/shared/src/remote.ts` to emit and parse `kingscode://` alongside `t3code://` compatibility if needed, and wire `kingscode://pair?...` in `apps/desktop/src-tauri/src/navigation.rs` so clicking a pairing link opens `AddEnvironmentDialog` prefilled.
- **Feature flags (`apps/web/src/kingsCodeFeatures.ts`):** Split `remoteAccess` into granular flags so we never expose dead cloud UI:
  - `remoteAccess: true` → multi-environment sidebar/switcher, `Settings → Environments`, `Settings → Sharing & access`, `AddEnvironmentDialog` (SSH + Pairing URL/Code + LAN/Tailscale), `AuthorizedClientsSettings`, `EnvironmentsMap`.
  - `cloudRelay: false` → keeps Clerk sign-in, T3 Connect, and relay install UI hidden.
  - `peerLinks: true` (in Phase 6) → `LinkedEnvironmentsSettings` and linked thread routes.
  - `guestLinks: false` → keeps guest share links hidden.

---

## 6. Headless CLI, Service Install & Daemon-Served Web/PWA UI

### 6.1 Standalone `kingscode` CLI Binary (`crates/daemon/src/bin/kingscode.rs`)

Promote `crates/daemon` from a Tauri-only embedded library into a first-class standalone server binary (`kingscode` or `kingscode-daemon`) supporting:

```text
kingscode serve
  --host <ip>              Bind address (default: 127.0.0.1)
  --port <port>            Listen port (default: 3773)
  --data-dir <path>        State directory (default: ~/.kingscode)
  --label <name>           Friendly machine name (default: hostname)
  --exposure <mode>        local-only | tailscale | lan | remote-reachable
  --public-host <host>     Expected Host header behind Caddy/Nginx/BYO tunnel
  --tailscale              Auto-configure `tailscale serve` HTTPS proxy to this port
  --web-dir <path>         Override directory for static Web/PWA bundle (else embedded)
  --no-web                 Disable serving the Web/PWA UI (API/WS only)
  --print-bootstrap-json   Emit one-line ready JSON + one-time token (used by SSH bootstrap)

kingscode pair
  --label <name>           Label for the pairing link (e.g. "iPhone", "Work Laptop")
  --ttl <duration>         Expiry (default: 10m)
  --scopes <preset|list>   owner | operator | readonly (default: owner)
  --peer                   Create a peer-link pairing code (for linking another daemon)
  --url <base-url>         Override advertised base URL (auto-detects Tailscale/LAN URL)
  --qr                     Render scannable ASCII QR code in terminal (default: true on TTY)

kingscode clients list
kingscode clients revoke <client-id | --all>

kingscode service install [--port 3773] [--tailscale] [--exposure ...]
kingscode service uninstall
kingscode service status
kingscode service logs

kingscode info             Print environmentId, label, endpoints, version
kingscode doctor           Check git, agent CLIs, tailscale, port availability
```

**Service installation (`crates/daemon/src/service_install.rs`):**
- **Linux (`systemd --user`):** Writes `~/.config/systemd/user/kingscode.service` (`Restart=on-failure`, `RestartSec=3`, inherits login PATH), runs `systemctl --user daemon-reload && systemctl --user enable --now kingscode.service`, and checks `loginctl show-user $USER -p Linger` (printing a hint to run `sudo loginctl enable-linger $USER` so the daemon stays alive after SSH logout).
- **macOS (`launchd`):** Writes `~/Library/LaunchAgents/com.kingscode.daemon.plist` (`RunAtLoad`, `KeepAlive`) and loads via `launchctl bootstrap gui/$(id -u)`.

### 6.2 Daemon-Served Web/PWA UI (Phone & Browser Access with Zero Hosting)

To let users open `https://my-server.tailnet.ts.net` from a phone, tablet, or browser on any computer with zero hosted infrastructure:

1. **Bundle static frontend:**
   - Build `apps/web/dist` during CI and either embed it into the headless binary via a Cargo feature (`--features embed-web` using `include_dir`/`rust-embed`, adding ~3–5 MB compressed) or ship `web/` next to the binary in the release tarball (embedding is cleanest for single-file SSH bootstrap + `install.sh`).
   - Add a `manifest.webmanifest` + app icons + viewport meta tags to `apps/web` so iOS Safari / Android Chrome / desktop browsers can "Add to Home Screen" as a standalone PWA.
2. **Axum static fallback router (`crates/daemon/src/web_ui.rs`):**
   - Serve `/assets/*` with immutable cache headers and SPA fallback (`index.html`) for client routes (`/`, `/pair`, `/settings/*`, `/<envId>/<threadId>`), **never** intercepting `/api/*`, `/ws`, `/mcp`, `/hooks/*`, or `/.well-known/*`.
   - Security headers on HTML responses: strict `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`.
3. **Browser/PWA auth flow:**
   - When `apps/web` detects it is running in a normal browser (no `window.__TAURI__`, not `test-bootstrap`), it calls `GET /api/auth/session` against `window.location.origin`.
   - If unauthenticated, it shows the pairing screen (`/pair`) — or automatically consumes `?code=...` from a scanned QR code (`https://my-box.ts.net/pair?code=...`), calling `POST /api/auth/browser-session` which sets the `HttpOnly` cookie and strips `?code=` from the URL bar via `history.replaceState`.
   - To open `/ws`, `KingsCodeDaemonClient` calls `POST /api/auth/websocket-ticket` (using the cookie) and sends the single-use ticket in `ClientFrame::Auth { token }`.
   - Once logged in on Server A's PWA, the user can also add Server B (`https://other-box.ts.net` + pairing code) in **Add Environment** (saved as a `BearerConnectionTarget` in IndexedDB/localStorage) and control **all** their servers from one browser tab on their phone!

### 6.3 Release Artifacts & One-Line Installer

Extend `.github/workflows/release.yml` (documented in `docs/releasing.md`) to build and publish headless CLI tarballs alongside existing desktop installers:

| Release Asset | Target Triple | Notes |
| --- | --- | --- |
| `kingscode-daemon-<version>-linux-x64.tar.gz` | `x86_64-unknown-linux-musl` (or conservative glibc) | Works on Ubuntu, Debian, Alpine, Fedora, RHEL, cloud VMs |
| `kingscode-daemon-<version>-linux-arm64.tar.gz` | `aarch64-unknown-linux-musl` | AWS Graviton, Oracle ARM, Raspberry Pi, Linux ARM VMs |
| `kingscode-daemon-<version>-macos-arm64.tar.gz` | `aarch64-apple-darwin` | Mac minis, Mac Studios |
| `kingscode-daemon-<version>-macos-x64.tar.gz` | `x86_64-apple-darwin` | Intel Macs |

All four hashes go into the existing `SHA256SUMS.txt`. Add `scripts/install.sh` (and publish at `https://kingscode.dev/install.sh` via `apps/marketing/public/install.sh`) that detects OS/arch, downloads from GitHub Releases, verifies SHA-256, installs to `~/.local/bin/kingscode` (or `~/.kingscode/bin/kingscode`), and prints next steps (`kingscode service install`).

---

## 7. Zero-Touch SSH Remote Server Bootstrap & Tailscale Bridge

### 7.1 Tauri SSH Manager (`apps/desktop/src-tauri/src/ssh.rs`)

Implement all SSH methods stubbed in `apps/web/src/bridge/installTauriDesktopBridge.ts:500-539`:

1. **`discover_ssh_hosts`:**
   - Parse `~/.ssh/config` (recursively following `Include` directives, skipping wildcards `*`/`?`) and `~/.ssh/known_hosts` (non-hashed hostnames + `[host]:port` entries).
   - Return `DesktopDiscoveredSshHost[]` so `AddEnvironmentDialog.tsx` autocompletes hosts immediately.
2. **`resolve_ssh_host`:**
   - Run `ssh -G <alias>` to get OpenSSH's authoritative resolved `hostname`, `user`, `port`, `identityfile`, and `proxyjump` without re-implementing OpenSSH config precedence bugs.
3. **`ensure_ssh_environment(target)`:**
   - Create a dedicated OpenSSH **ControlMaster** socket under `<app_cache_dir>/ssh-ctrl/<hash>.sock` (`ControlMaster=auto`, `ControlPersist=yes`, `ServerAliveInterval=15`, `ServerAliveCountMax=3`).
   - Support interactive password/passphrase/2FA prompts via a tiny `SSH_ASKPASS` helper script (`SSH_ASKPASS_REQUIRE=force`) that sends a prompt event to the webview (`SshPasswordPromptDialog.tsx`) and awaits `resolve_ssh_password_prompt`.
   - Execute a single POSIX `/bin/sh` bootstrap script over the ControlMaster connection:
     1. Detect `uname -s` / `uname -m` → map to release target (`linux-x64`, `linux-arm64`, `macos-arm64`, `macos-x64`).
     2. Check `~/.kingscode/bin/kingscode --version` against desktop's expected protocol/version.
     3. If missing or outdated:
        - Try `curl` / `wget` to fetch `kingscode-daemon-<version>-<target>.tar.gz` + `SHA256SUMS.txt` from GitHub Releases and verify SHA-256 into `~/.kingscode/bin/kingscode.tmp` → atomic `mv`.
        - **Air-gapped fallback:** If the remote server has no outbound internet, desktop downloads the matching tarball locally and streams it over the existing SSH stdin (`ssh ... 'cat > ~/.kingscode/bin/kingscode.tmp && chmod +x ...'`).
     4. Check if a daemon is already running for `~/.kingscode` (via lock/port file `~/.kingscode/daemon.json`); if not, launch detached (`nohup ~/.kingscode/bin/kingscode serve --host 127.0.0.1 --port 0 --no-web --print-bootstrap-json </dev/null >>~/.kingscode/daemon.log 2>&1 &`).
     5. Ask the running daemon (via `kingscode pair --local-bootstrap` reading the local Unix/loopback owner socket or daemon-written owner token file with `0600` perms) for a one-time bootstrap token and remote loopback port.
   - Pick a free local loopback port on desktop (`127.0.0.1:<local_port>`) and attach forwarding to the ControlMaster:
     `ssh -S <ctrl_sock> -O forward -L 127.0.0.1:<local_port>:127.0.0.1:<remote_port> <host>`.
   - Return `DesktopSshEnvironmentBootstrap { httpBaseUrl: "http://127.0.0.1:<local_port>", wsBaseUrl: "ws://127.0.0.1:<local_port>/ws", bootstrapToken, remotePort }` so `platform.ts` exchanges the bootstrap token via `POST /oauth/token` and hands off to `EnvironmentRegistry`.
4. **Health & Reconnect:**
   - Watch the ControlMaster process; if the laptop wakes from sleep and the SSH tunnel drops, `ConnectionSupervisor` triggers re-prepare → `ensure_ssh_environment` re-establishes ControlMaster + port forward and re-attaches to the **same already-running remote daemon** (zero interrupted agent turns!).
5. **`disconnect_ssh_environment`:**
   - Cancels the SSH port forward (`ssh -O exit`) cleanly without killing the remote daemon (so background agents keep running on the server).

### 7.2 Tailscale & LAN Exposure (`crates/daemon/src/exposure.rs` + `apps/desktop/src-tauri/src/exposure.rs`)

Implement the stubbed methods in `installTauriDesktopBridge.ts:540-561`:
- **`getServerExposureState` / `setServerExposureMode`:** Persists `exposure_mode` to `environment_meta`, updates `DaemonState`'s live `ExposurePolicy`, and (if switching between `127.0.0.1` and `0.0.0.0`/LAN) cleanly rebinds the listener or prompts a quick daemon listener swap.
- **`setTailscaleServeEnabled(enabled)`:**
  - Probes `tailscale status --json` to find `Self.DNSName` (e.g. `my-mac.tail1234.ts.net`) and verify Tailscale is logged in.
  - When enabled: runs `tailscale serve --bg --https=443 http://127.0.0.1:<port>` (or configurable HTTPS port so it doesn't collide with other services, e.g. `--https=8443`), records the exact URL (`https://<dnsName>:<httpsPort>`), and adds `<dnsName>` to allowed `Host`/`Origin` sets.
  - When disabled: runs `tailscale serve --https=<httpsPort> off`.
- **`getAdvertisedEndpoints`:** Returns structured `AdvertisedEndpoint[]` (`packages/contracts/src/remoteAccess.ts`):
  - Loopback (`http://127.0.0.1:<port>`)
  - Tailscale Serve HTTPS (`https://<node>.<tailnet>.ts.net`, `reachability: "private-network"`, `hostedHttpsApp: "compatible"`)
  - Non-loopback LAN IPv4 addresses when `exposure_mode == "lan"` (`reachability: "lan"`, `hostedHttpsApp: "mixed-content-blocked"` unless behind TLS)
  - Configured `--public-host` (`reachability: "public"`, `hostedHttpsApp: "compatible"`)

---

## 8. Remote Preview Port Forwarding

KingsCode already has an in-app browser preview (`apps/desktop/src-tauri/src/preview.rs`, `apps/web/src/client/kingsCodePreview.ts`) and local dev-server discovery (`crates/daemon/src/local_servers.rs`). Extending it to remote servers requires two pieces:

### 8.1 Linux Dev-Server Discovery (`crates/daemon/src/local_servers.rs`)

Today `local_servers.rs:35` only discovers listening TCP ports on macOS (`ps` + `lsof`). Add a `#[cfg(target_os = "linux")]` implementation:
- Walk descendant PIDs of tracked PTY / agent / setup process groups via `/proc/<pid>/stat` (PPID graph).
- Read listening TCP sockets from `/proc/net/tcp` and `/proc/net/tcp6` (state `0A` = `LISTEN`) and map socket inodes (`socket:[inode]`) found in `/proc/<pid>/fd/*` to the descendant PIDs.
- Pure `/proc` reading needs **no `lsof` or `ss` binary** installed on minimal Linux containers/VMs, runs in a few milliseconds, and respects the same adaptive polling backoff.

### 8.2 Forwarding Remote Dev Servers to the Client

Two complementary mechanisms so previews work everywhere:

1. **SSH Hosts (Desktop) — Dynamic SSH ControlMaster Port Forward (Preferred for SSH):**
   - When the user clicks Preview on a discovered server (`127.0.0.1:3000`) on an SSH environment, desktop allocates a free local port (`127.0.0.1:<local_preview_port>`) and executes:
     `ssh -S <ctrl_sock> -O forward -L 127.0.0.1:<local_preview_port>:127.0.0.1:3000 <host>`.
   - Desktop's preview webview opens `http://127.0.0.1:<local_preview_port>`.
   - **Why this is great:** Absolute URLs (`/assets/app.js`), cookies, Service Workers, and Vite/Next.js WebSocket HMR work **100% identically** to localhost with zero HTML/URL rewriting.
   - Forward is torn down automatically (`-O cancel`) when the preview tab closes or the environment disconnects.
2. **Tailscale / LAN / Browser PWA Hosts — Authenticated Daemon Preview Proxy:**
   - Add a `preview.open_tunnel` RPC (`preview:operate` scope) on `crates/daemon` that mints a short-lived capability token bound to a specific discovered `(host: 127.0.0.1, port)` (never arbitrary SSRF targets—must be `127.0.0.1`/`::1` and either discovered by `LocalServerMonitor` or explicitly confirmed by the user).
   - **On Desktop (for Tailscale/LAN hosts):** Tauri spins up a lightweight local loopback HTTP+WS proxy on `127.0.0.1:<local_preview_port>` that forwards each TCP/HTTP/WS request over the authenticated HTTPS/WSS tunnel endpoint on the remote daemon (`GET /api/preview-tunnel/{token}` WS binary byte-stream tunnel). Again, the preview webview sees `http://127.0.0.1:<local_preview_port>` so absolute paths and HMR work with zero rewriting!
   - **On Browser/Phone PWA (no local Tauri proxy):** Open `https://<remote-daemon>/api/preview-proxy/{token}/...` (HTTP + WS reverse proxy with cookie-bound session verification) for quick mobile previewing.

---

## 9. Cross-Instance Agent Peer Links (`/mcp` + Thread Streaming)

Peer Links let Machine A pair with Machine B so that:
- Agents running on Machine A can discover Machine B, inspect its projects/threads, and delegate tasks to agents on Machine B.
- The user viewing Machine A can click straight into a linked thread running on Machine B (already routed in `apps/web/src/routes/_chat.linked.$viaEnvironmentId.$linkedEnvironmentId.$linkedThreadId.tsx`).

### 9.1 SQLite Migration (`crates/core/migrations/0030_peer_links.sql`)

```sql
CREATE TABLE peer_links (
    environment_id TEXT PRIMARY KEY,        -- Peer's persistent environmentId
    label TEXT NOT NULL,
    urls_json TEXT NOT NULL,                -- Ordered list of base URLs to try (Tailscale, LAN, HTTPS)
    access_json TEXT NOT NULL,              -- AuthMcpClientAccess (permissions, project allowlist)
    bearer_token TEXT NOT NULL,             -- Peer-issued auth_clients bearer token (DB file is 0600)
    linked_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER,
    last_reached_at_ms INTEGER,
    last_error TEXT
);
```

### 9.2 Peer-Side Endpoints (`crates/daemon/src/peer_links.rs` + `crates/daemon/src/mcp/`)

1. **Pairing:** Machine B generates a peer pairing code (`kingscode pair --peer` or Settings → Connections → Pair peer). Machine A calls `peerLinks.link({ url, alternateUrls, pairingCode, access, expectedEnvironmentId })`:
   - Probes `GET /.well-known/t3/environment` across candidate URLs to verify `environmentId` (rejecting self-links and mismatched IDs, matching `PeerLinkError` reasons in `packages/contracts/src/peerLink.ts:74-90`).
   - Exchanges `pairingCode` at `POST /oauth/token` on Machine B for a scoped `auth_clients` token (`client_surface = "peer"`, `mcp_access_json = access`).
   - Stores the link in Machine A's `peer_links` table.
2. **Peer Thread Serving on Machine B:**
   - Implement the exact routes defined in `packages/contracts/src/peerLink.ts:111-114`:
     - `GET /api/links/thread/stream?threadId=...&afterSeq=...` (SSE or WS carrying the thread snapshot + live events)
     - `GET /api/links/thread/history?threadId=...&cursor=...`
     - `GET /api/links/thread/item?threadId=...&itemId=...`
   - Authenticated strictly by the peer's bearer token and filtered against `mcp_access_json` (e.g. allowed project IDs / read permissions).
3. **External Peer Auth on `POST /mcp` (`crates/daemon/src/mcp/sessions.rs`):**
   - Today `POST /mcp` only accepts ephemeral per-agent-session tokens minted when spawning an agent.
   - Extend `McpHub` to also accept valid `auth_clients` peer bearer tokens (still strictly rejecting any request carrying an `Origin` header), constructing a `PeerMcpContext` enforcing `AuthMcpClientAccess` (allowed projects, read-only vs operate, worktree-only vs local).
4. **Daemon RPCs & Local Agent MCP Tools:**
   - Wire all 10 `peerLinks.*` methods in `crates/daemon/src/ws.rs` (matching `docs/ui-parity.md:314-323`): `list`, `names`, `link`, `unlink` (which also attempts to call `/api/auth/logout` on the peer so revocation is clean), `answerRequest`, `subscribeThread`, `threadHistoryPage`, `threadItem`, `pairClient`, `pairLink`.
   - Expose concise peer tools to local agents via `crates/daemon/src/mcp/tools/`:
     - `peer_list` — list reachable linked machines & their projects
     - `peer_thread_launch` / `peer_thread_send` / `peer_thread_read` — proxy the corresponding MCP tool call to the target peer's `POST /mcp` using its stored bearer token.
   - Note: For an SSH-only machine B, Machine A can link to B via B's Tailscale/LAN URL, or via a persistent SSH tunnel URL (`http://127.0.0.1:<port>`).

---

## 10. Phased Delivery Plan

Each phase is shippable, independently testable, and keeps single-machine desktop behavior intact.

### Phase 1 — Multi-Instance Foundation (No Networking Yet)
**Goal:** One KingsCode UI can connect to multiple local daemons simultaneously (proven by automated tests spinning up 2 `kingscode-daemon` instances on different ports).
- [ ] Add migration `0029_remote_control.sql` (`environment_meta`, `auth_pairing_tokens`, `auth_clients`).
- [ ] Replace hardcoded `"kingscode-local"` in `crates/daemon/src/lib.rs:191` and `http.rs:248` with persisted UUID + hostname label.
- [ ] Refactor `KingsCodeDaemonClient` (`apps/web/src/client/daemonClient.ts`) and `createKingsCodeRpcSessionLayer` (`apps/web/src/client/kingsCodeAdapter.ts:6320`) from global singleton to per-`PreparedConnection` instances.
- [ ] Update `apps/web/src/connection/platform.ts` to read primary `environmentId`/`label` from `/.well-known/t3/environment`.
- [ ] Scope attachment uploads, asset URLs, and history HTTP calls (`kingsCodeHistoryHttp.ts`) per `environmentId`.
- [ ] Add daemon RPC `filesystem.browse` and switch `WS_METHODS.filesystemBrowse` off Tauri IPC; gate local-only actions (`open_in_editor`, native folder picker) to the local environment.
- [ ] **Verification:** Playwright E2E test connecting `apps/web` to two separate `kingscode-daemon-test` instances, creating threads on both, streaming PTYs/deltas concurrently, and verifying zero cross-talk.

### Phase 2 — Auth, Pairing, Scopes & Direct/Tailscale Exposure
**Goal:** Two KingsCode desktops (or a desktop + manual daemon) can pair over Tailscale or LAN with scoped credentials and client revocation.
- [ ] Implement `crates/daemon/src/auth_http.rs`: `/api/auth/session`, `/oauth/token`, `/api/auth/browser-session`, `/api/auth/logout`, `/api/auth/websocket-ticket`, `/api/auth/pairing-token`, `/api/auth/pairing-links/revoke`, `/api/auth/clients/revoke`, `/api/auth/clients/revoke-others`.
- [ ] Extend `ws.rs` first-frame auth to accept `LaunchToken`, persisted `auth_clients` bearer token, or single-use WS ticket; track active WS handles per `client_id` for immediate disconnect on revoke; enforce `AuthScope` per RPC method.
- [ ] Wire `subscribeAuthAccess` stream and pairing/revocation RPCs in `kingsCodeAdapter.ts`.
- [ ] Update `crates/daemon/src/middleware.rs` with `ExposurePolicy` (`local-only`, `tailscale`, `lan`, `remote-reachable`) and rate-limiting on pairing endpoints.
- [ ] Implement `crates/daemon/src/exposure.rs` + Tauri bridge commands (`getServerExposureState`, `setServerExposureMode`, `setTailscaleServeEnabled`, `getAdvertisedEndpoints`).
- [ ] Relax `apps/desktop/src-tauri/tauri.conf.json` CSP for remote `https:`/`wss:` origins; normalize `kingscode://pair` deep link handling.
- [ ] Split `KINGSCODE_SUPPORTS.remoteAccess` vs `cloudRelay` / `guestLinks` and turn on `remoteAccess` for Environments, Sharing & access, Authorized clients, and Add Environment.
- [ ] **Verification:** Rust integration tests for pairing exchange, brute-force rate limit, scope denial (`403`), instant WS kick on client revocation, and Origin/Host rejection across all 4 exposure modes.

### Phase 3 — Headless CLI, Service Install, Release Tarballs & Daemon-Served PWA
**Goal:** Users can run `curl -fsSL https://kingscode.dev/install.sh | sh && kingscode service install && kingscode pair` on any Linux/macOS server and control it from desktop OR phone browser with zero KingsCode servers.
- [ ] Add standalone CLI binary `crates/daemon/src/bin/kingscode.rs` (`serve`, `pair` with terminal QR, `clients`, `service install/uninstall/status/logs`, `info`, `doctor`).
- [ ] Add `crates/daemon/src/web_ui.rs` serving embedded/bundled `apps/web/dist` with strict headers + PWA `manifest.webmanifest`.
- [ ] Wire browser-mode auth bootstrap in `apps/web` (`GET /api/auth/session` → `/pair` cookie exchange → `/api/auth/websocket-ticket` for WS) and audit mobile viewport responsiveness on thread/terminal/diff views.
- [ ] Add headless Linux (`x64`, `arm64`) and macOS (`arm64`, `x64`) tarballs to `.github/workflows/release.yml` + `SHA256SUMS.txt` + `install.sh`.
- [ ] **Verification:** Docker/Linux VM smoke test installing from tarball, starting under `systemd --user` (or foreground), pairing from mobile Safari/Chrome over Tailscale Serve HTTPS, running an agent turn + PTY, and revoking the phone session.

### Phase 4 — Zero-Touch SSH Server Bootstrap
**Goal:** Desktop users pick a host from `~/.ssh/config` in Add Environment and connect with one click—no manual server install required.
- [ ] Implement `apps/desktop/src-tauri/src/ssh.rs`: `~/.ssh/config` & `known_hosts` discovery, `ssh -G` resolution, ControlMaster lifecycle, `SSH_ASKPASS` bridge to `SshPasswordPromptDialog.tsx`.
- [ ] Implement POSIX remote bootstrapper (OS/arch probe, GitHub Releases download + `SHA256SUMS.txt` verify, air-gapped stdin upload fallback, detached `kingscode serve` launch, bootstrap token handoff, local `-L` port forward).
- [ ] Wire `discoverSshHosts`, `resolveSshHost`, `ensureSshEnvironment`, `disconnectSshEnvironment`, and password-prompt events in `apps/web/src/bridge/installTauriDesktopBridge.ts` and `apps/desktop/src-tauri/src/lib.rs`.
- [ ] Add SSH reconnect-on-wake recovery without interrupting remote turns.
- [ ] **Verification:** Integration test against a local `sshd` container (password + key auth, fresh server with no binary, already-running daemon re-attach, tunnel drop & auto-recovery).

### Phase 5 — Remote Preview Port Forwarding
**Goal:** Dev servers running on remote Linux/macOS boxes appear in the Preview picker and load cleanly locally (including HMR).
- [ ] Add Linux `/proc` dev-server discovery to `crates/daemon/src/local_servers.rs`.
- [ ] Add SSH ControlMaster dynamic `-L` forward management in `apps/desktop/src-tauri/src/ssh.rs` for SSH environments.
- [ ] Add `preview.open_tunnel` RPC + `GET /api/preview-tunnel/{token}` (WS byte-stream tunnel for desktop loopback proxy on Tailscale/LAN hosts) and `GET /api/preview-proxy/{token}/...` (for browser/phone PWA) with strict loopback-only target allowlisting.
- [ ] Wire `apps/web/src/client/kingsCodePreview.ts` and `apps/desktop/src-tauri/src/preview.rs` to open forwarded local URLs transparently.
- [ ] **Verification:** Start a Vite dev server inside a remote Linux PTY, confirm auto-discovery in the local UI, open preview, edit a file, and verify HMR updates live.

### Phase 6 — Cross-Instance Agent Peer Links
**Goal:** Agents on Machine A can inspect and delegate work to Machine B over direct authenticated `/mcp` links, and users can view linked threads inline.
- [ ] Add migration `0030_peer_links.sql` (`peer_links` table).
- [ ] Implement `crates/daemon/src/peer_links.rs`: peer pairing handshake, multi-URL probing, `peerLinks.*` WS RPCs, and `/api/links/thread/{stream,history,item}` endpoints.
- [ ] Extend `crates/daemon/src/mcp/sessions.rs` to authenticate scoped `peer` tokens (enforcing `AuthMcpClientAccess` project/permission boundaries) and add `peer_list` / `peer_thread_*` tools in `crates/daemon/src/mcp/tools/`.
- [ ] Wire `peerLinks.*` in `kingsCodeAdapter.ts`, enable `KINGSCODE_SUPPORTS.peerLinks = true`, and update `docs/ui-parity.md` and `docs/feature-restoration.md`.
- [ ] **Verification:** Two-daemon integration test where Daemon A links to Daemon B with project-scoped permissions, an agent on Daemon A launches a thread on Daemon B via `peer_thread_launch`, unauthorised project access is denied, and revoking the peer on Daemon B immediately cuts off both `/mcp` and live thread streaming.

---

## 11. Security & Operational Checklist Before Shipping

- [ ] `local-only` remains the default on every desktop install; off-loopback exposure is always opt-in.
- [ ] All pairing codes, bearer tokens, and WS tickets are 256-bit cryptographically random (`getrandom`), stored hashed (`SHA-256`) on disk where appropriate, and compared in constant time (`subtle::ConstantTimeEq`).
- [ ] Pairing code exchange enforces per-IP rate limiting + single-use default + short default TTL (10 min).
- [ ] Revoking a paired client immediately closes its active WebSockets and invalidates its cookie/bearer token and active preview tunnel tokens.
- [ ] `/mcp` and `/hooks/*` refuse any request carrying an `Origin` header (even in remote exposure modes).
- [ ] Preview proxy/tunnel strictly refuses non-loopback targets (prevents SSRF into cloud metadata `169.254.169.254` or internal corporate networks).
- [ ] `pnpm protocol:check && pnpm build:web && pnpm check:rust && pnpm test:rust` passes cleanly after each phase, with zero Rust clippy/unwrap violations.
