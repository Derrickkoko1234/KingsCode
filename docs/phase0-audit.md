# Phase 0 Audit: Forked `pingdotgg/t3code` (`v0.1.13`) UI & Tauri v2 Migration Boundary

Date: 2026-11-28  
Upstream Tag / Commit: `pingdotgg/t3code` `v0.1.13` (`bc0f04da94f64b5e487c598761a43b4cf06b2ac9`, MIT License)

---

## 1. Upstream Fork Scope & Dependency Audit

KingsCode forks the **actual `pingdotgg/t3code` (`v0.1.13`) `apps/web` React UI** along with its **30 transitive pure-TypeScript workspace packages** under `packages/` (`client-runtime`, `contracts`, `shared`, `effect-acp`, `provider-*`, `secret-provider-*`, `issue-tracker-linear`, `source-control-*`, and test helper workspaces required by `pnpm install`), leaving out upstream `apps/server`, `apps/desktop` (Electron), `apps/mobile`, `apps/marketing`, `evals/`, and `infra/`.

### Key Technical Findings (`apps/web`)

| Concern                       | Forked Upstream Detail (`v0.1.13`)                                                                          | KingsCode Phase 0 Status / Action                                                                                                                                                                                                  |
| ----------------------------- | ----------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| CSS / Theme System            | Tailwind CSS `4.3.3` + `@tailwindcss/vite` (`apps/web/src/index.css`)                                       | Preserved verbatim. Requires **Safari 16.4+ / macOS 13.3+**; `minimumSystemVersion` set to `13.3` in [tauri.conf.json](../apps/desktop/src-tauri/tauri.conf.json).                                                                 |
| Typography                    | `@fontsource-variable/inter` `^5.3.0`                                                                       | Bundled locally inside `dist/assets/` (OFL).                                                                                                                                                                                       |
| Build Tooling                 | `vite-plus` `1.8.0` (`@voidzero-dev/vite-plus-core` `8.3.8001`), React `19.3.0`, `@tanstack/react-router`   | Runs cleanly on local Node `22.23.4`. Removed upstream `../../scripts/lib/*` imports and `thirdPartyLicensesPlugin` from [vite.config.ts](../apps/web/vite.config.ts); pinned dev server to `127.0.0.1:5733` (`strictPort: true`). |
| Terminal Emulator             | `libghostty-wasm` (`apps/web/src/terminal/ghostty/`)                                                        | Upstream `v0.1.13` uses `libghostty-wasm` (bundled in `dist/assets/ghostty-write-pty-*.wasm`), not `xterm.js`. Verify WKWebView rendering during live smoke test.                                                                  |
| Diff Viewer & Rich Views      | `@pierre/diffs`, `@pierre/trees`, `@pierre/words`, `pdfjs-dist`, `sql.js`, `katex`, `@tiptap/*`             | Requires `'wasm-unsafe-eval'` in `script-src` and `worker-src 'self' blob:` in Tauri CSP.                                                                                                                                          |
| Production CSP & Boot Theme   | Upstream `index.html` embedded a 670-line inline theme-boot `<script>`                                      | Extracted pre-paint theme script into [boot-theme.js](../apps/web/public/boot-theme.js) loaded with `<script src="/boot-theme.js"></script>` so [index.html](../apps/web/index.html) has **zero inline `<script>` tags**.          |
| Auth & Telemetry (`@clerk/*`) | `@clerk/clerk-js` / `@clerk/react` dynamically imported only when `VITE_CLERK_PUBLISHABLE_KEY` is non-empty | Left `VITE_CLERK_PUBLISHABLE_KEY` and `VITE_T3CODE_RELAY_URL` hardcoded to `""` in [vite.config.ts](../apps/web/vite.config.ts) so Clerk & T3 Relay stay disabled.                                                                 |

### Third-Party Asset & Trademark Cleanup (`TRADEMARK.md` Compliance)

- **Attribution & License:** Preserved `Copyright (c) 2026 T3 Tools Inc.` in [LICENSE](../LICENSE) and added an explicit non-affiliation notice in [NOTICE.md](../NOTICE.md).
- **Removed:** `.well-known/` universal links, all upstream T3 `.png`/`.ico` splash/favicon files, `T3AppIcon` external `../../../../assets/prod/t3-black-web-apple-touch-180.png` reference, `T3Wordmark` SVG paths, and all `https://t3.codes/*` URLs in `branding.ts`, `legalLinks.ts`, `bootError.ts`, and `InstallT3Commands.tsx`.
- **Replaced With:** Original KingsCode geometric crown icon set under [apps/desktop/src-tauri/icons/](../apps/desktop/src-tauri/icons/) and [apps/web/public/](../apps/web/public/), plus `"KingsCode"` branding in `SidebarChrome.tsx`, `standalone-page.tsx`, `clientMetadata.ts`, `index.html`, and `manifest.webmanifest`.

---

## 2. `DesktopBridge` Shim & Keep-vs-Drop Inventory

`apps/web/src/bridge/installTauriDesktopBridge.ts` installs `window.desktopBridge` before `main.tsx` loads in [bootstrap.ts](../apps/web/src/bootstrap.ts):

### Implemented / Active in Tauri v2

| `DesktopBridge` Surface                                                                         | Phase 0 Implementation (`installTauriDesktopBridge.ts`)                                                                             | Phase 1+ Target                                                       |
| ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| `getAppBranding`, `getClientPlatform`                                                           | Returns `"KingsCode"`, `Dev`/`Beta`, detected `"darwin"`/`"win32"`/`"linux"`                                                        | Same                                                                  |
| Titlebar drag & traffic-light inset                                                             | Sets `--desktop-window-controls-inset: 90px` (macOS) + delegated `.drag-region` `startDragging()` / double-click `toggleMaximize()` | Same                                                                  |
| `pickFolder`                                                                                    | `@tauri-apps/plugin-dialog` (`open({ directory: true })`)                                                                           | Same                                                                  |
| `openExternal`                                                                                  | Tauri `invoke("open_external_url")` (`http:`/`https:` allowlist via `tauri-plugin-opener`)                                          | Same                                                                  |
| `setTheme`, `revealWindow`                                                                      | `getCurrentWindow().setTheme(...)`, `.show()` + `.setFocus()`                                                                       | Same                                                                  |
| `showContextMenu`                                                                               | Delegates to `apps/web/src/contextMenuFallback.ts`                                                                                  | Keep DOM menu or native Tauri menu                                    |
| `getClientSettings`, `setClientSettings`                                                        | Persists via `apps/web/src/clientPersistenceStorage.ts` (`localStorage`)                                                            | Keep or back by daemon config                                         |
| `getLocalEnvironmentEnabled`, `getLocalEnvironmentBootstraps`, `getLocalEnvironmentBearerToken` | Returns `false` / `[]` / `""` in Phase 0 so `readPrimaryEnvironmentTarget()` does not fall back to `tauri://localhost`              | Flip to `true` + populate from `async invoke("get_daemon_bootstrap")` |
| `probeRemoteEditors` / external editor                                                          | Stubbed (`[]`)                                                                                                                      | `open_in_editor(editorId, path)` closed Rust enum                     |
| Unfocused notifications & window state                                                          | —                                                                                                                                   | `tauri-plugin-notification` + `tauri-plugin-window-state`             |

### Stubbed / Disabled as Out of Scope for v1

- **Relay / Auth / Cloud:** `getRelayTelemetryEnabled` (`false`), `@clerk/*` (`VITE_CLERK_PUBLISHABLE_KEY = ""`)
- **Remote Hosts / Virtualization:** `discoverSshHosts`, `ensureSshEnvironment`, `getServerExposureState`, `setTailscaleServeEnabled`, `getWslState`, `toLocalBackendPath`
- **Embedded Browser Preview:** `preview.*` (`DesktopPreviewBridge`) — deferred to post-v1; localhost links open in system browser
- **SnapShot & Apple Speech:** `getSnapShotState` (`unavailable`), `requestSnapShotPermissions`, `appleSpeech` omitted (`undefined`)
- **Electron Auto-Updater / CLI Installer:** `getUpdateState` (`disabled`), `cliCommand` (`supported: false`) — Tauri updater deferred to Phase 4

---

## 3. Open Backend Integration Decision Entering Phase 1

**Decision & Phase 1 Implementation (Locked: Option 1a):** Implemented **Option 1a** — lean Rust WebSocket protocol (`crates/protocol` → `packages/protocol` via `ts-rs`) paired with a thin frontend adapter layer (`apps/web/src/client/kingsCodeAdapter.ts`, `daemonClient.ts`, `daemonBootstrap.ts`, and `deltaBatcher.ts`) plugged into `@t3tools/client-runtime`'s `RpcSessionFactory` and `SessionStateLoader` seams.

Upstream `apps/web` + `@t3tools/client-runtime` already ships the full Effect-based WebSocket RPC client, stores, timeline, diff panel, and `libghostty-wasm` terminal wiring. Entering Phase 1, confirm one of two backend integration paths:

- **(1a) Client Adapter Layer:** Keep our lean `crates/protocol` Rust WebSocket schema (`packages/protocol`) and write an adapter inside `apps/web` translating Rust daemon frames into the store shapes the UI expects.
- **(1b) Compatible RPC Subset in Rust:** Have `crates/daemon` implement T3 Code's existing WebSocket RPC subset for v1 features (projects, threads, turns, approvals, diffs, PTYs) so almost zero UI/store code needs modification.
