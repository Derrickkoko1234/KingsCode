# Feature restoration tracker

KingsCode's UI comes from T3 Code, but the KingsCode daemon doesn't support every feature yet. Instead of deleting those features, we **hid** them. The upstream components are all still in the tree. This file lists everything that is hidden, shown but unavailable, or left out, and what it takes to bring each back.

Sources of truth:

- **Hidden UI:** the flags in [`apps/web/src/kingsCodeFeatures.ts`](../apps/web/src/kingsCodeFeatures.ts) (`KINGSCODE_SUPPORTS`). To find every hidden entry point for a feature, run `rg "KINGSCODE_SUPPORTS.<flag>" apps/web/src`.
- **Daemon requests:** [`docs/ui-parity.md`](./ui-parity.md) and `apps/web/src/client/kingsCodeUnsupported.ts` record the status of each UI request: wired, empty, unavailable or stream-idle.
- **Guard tests:**
  - `apps/web/src/kingsCodeFeatures.test.ts` keeps hidden pages and rows out of navigation and search.
  - `apps/web/src/client/kingsCodeUnsupported.test.ts` fails if a request has no status.

## How to bring a feature back

1. Build the daemon side (Rust RPCs in `crates/`), and wire the matching requests in `invokeRpcMethod` (`apps/web/src/client/kingsCodeAdapter.ts`).
2. Move those requests out of the empty/unavailable tables in `kingsCodeUnsupported.ts` into `WIRED_RPC_METHODS`, and update their rows in `ui-parity.md`.
3. Set the feature's flag in `kingsCodeFeatures.ts` to `true`.
4. Update `kingsCodeFeatures.test.ts` and tick the feature below.

## Feature flags (`KINGSCODE_SUPPORTS`)

| Status | Flag | What is hidden | Where it is gated | Needed before re-enabling |
| --- | --- | --- | --- | --- |
| [x] | `git` | Git status, diffs and the Diff tab, branch picker and branch switching, git actions (commit, push, init) in thread details, Git fetch interval setting. | `ChatView.tsx`, `RightPanelTabs.tsx`, `chat/ThreadDetailsPanel.tsx`, `chat/ThreadDetailsItemsMenu.tsx`, `settings/BackgroundActivitySettings.tsx` | Restored (`KINGSCODE_SUPPORTS.git = true`) via `crates/git` and `crates/daemon/src/git_rpc.rs`. `ui-parity.md` → Source control. |
| [x] | `worktrees` | Worktree threads (new-thread workspace picker, managed `~/.kingscode/worktrees`), Settings → Worktrees, project worktree settings. | `ChatView.tsx`, `settings/SettingsPanels.tsx`, `settings/ProjectSettingsPanel.tsx`, `settings/ProjectDefaultsSettings.tsx`, `settings/LabsSettingsPanel.tsx`, `settings/settingsSearch.ts` | Restored (`KINGSCODE_SUPPORTS.worktrees = true`) via locked managed worktrees, `launchThread` worktree strategies, and `getWorktreeThreadIds`. |
| [ ] | `pullRequests` | Pull requests page and sidebar button, PR panel/tab, PR rows in thread details, PR auto-settle, PR linking and in-app PR links, issues page and issue trackers (Linear), Settings → Source control & issues, publish/clone wizards and clone sources in the command palette. The Diffs settings page is labelled "Diffs" instead of "Diffs & pull requests". | `routes/_chat.pull-requests.tsx`, `routes/_chat.issues.tsx`, `sidebar/SidebarChrome.tsx`, `CommandPalette.tsx`, `RightPanelTabs.tsx`, `chat/ThreadDetailsPanel.tsx`, `settings/SettingsPanels.tsx`, `settings/settingsSearch.ts`, `hooks/usePullRequestLinking.ts`, `lib/openPullRequestLink.ts`, `ChatView.tsx` | `gh`/host integration for PR list and status, source control discovery, publish and clone. Needs `git`. `ui-parity.md` → Pull requests, Issues, Source control. |
| [ ] | `remoteAccess` | KingsCode Connect / relay, pairing and the mobile app row, Settings → Environments and Sharing & access, other machines, guest links and sharing, "use in another app" (outside MCP clients), Labs linked environments. | `settings/SettingsPanels.tsx`, `settings/LabsSettingsPanel.tsx`, `settings/settingsSearch.ts`, `CommandPalette.tsx`, `chat/guestShareAvailability.ts` | A KingsCode-owned relay/pairing service and mobile app. Today these screens point at T3's hosted services. Clerk and relay are also disabled in `apps/web/vite.config.ts`. |
| [ ] | `workflows` | Workflows page, workflows palette entry, Labs workflows. | `routes/_chat.workflows.tsx`, `settings/LabsSettingsPanel.tsx` | Daemon workflow runner. `ui-parity.md` → Workflows. |
| [ ] | `scheduledTasks` | Settings → Scheduled tasks, automations in thread details. | `settings/settingsSearch.ts`, `chat/ThreadDetailsPanel.tsx`, `chat/ThreadDetailsItemsMenu.tsx` | Daemon scheduler. `ui-parity.md` → Workflows, scheduled tasks. |
| [x] | `usage` | Usage page (cost, tokens, charts, model table, price overrides), sidebar Usage button and shortcut, provider usage limits, usage limits in thread details. | `routes/_chat.usage.tsx`, `sidebar/SidebarChrome.tsx`, `CommandPalette.tsx`, `shortcuts/commandPaletteCommands.ts`, `chat/ThreadDetailsPanel.tsx`, `chat/ThreadDetailsItemsMenu.tsx` | Restored (`KINGSCODE_SUPPORTS.usage = true`) via `crates/usage`: `usage.summary` scans Claude Code and Codex transcripts priced with LiteLLM rates, `usage.refresh_rates`, and probe `usageLimits` (Claude `get_usage`, Codex rollout `rate_limits`). OpenCode and Antigravity usage are not scanned yet. |
| [ ] | `usageLimitExtras` | Usage limit hubs (CLIProxy/HTTP sources) in Settings → Providers, and the Settings → General "Usage limits" rows that resume or snooze threads when limits reset. | `settings/SettingsPanels.tsx`, `settings/ProviderSettingsPanel.tsx`, `settings/settingsSearch.ts` | Daemon polling of usage limit hubs into `usageLimitSources`, and a scheduler that resumes or snoozes limited threads. |
| [ ] | `preview` | In-app browser preview and Browser settings, simulator/emulator devices and Devices settings, Labs Simlock, preview shortcuts, Browser/Device right-panel tabs. | `RightPanelTabs.tsx`, `settings/LabsSettingsPanel.tsx`, `settings/settingsSearch.ts`, `shortcuts/chatRouteCommands.ts` | Embedded preview (deferred to post-v1 in the plan) and device streaming. The 3D device frame also needs the Apple models (see "Excluded assets"). |
| [ ] | `welcomeSetup` | The T3 first-run Welcome page (`/welcome` redirects to `/`), the About → Welcome page row, first-run setup in the root route. | `routes/welcome.tsx`, `routes/__root.tsx`, `settings/SettingsPanels.tsx` | A KingsCode onboarding flow (choose a project folder, install and sign in to an agent). The T3 page also sets up cloud and the phone app. |
| [ ] | `t3Services` | GitHub star prompt for T3's repository, "T3 Code for GitHub" app install prompt. | `GitHubStarPrompt.tsx`, `sourceControlAppAccessToast.ts` | Replace them with KingsCode's own repository and GitHub app, or leave them off. |
| [ ] | `voice` | Voice transcription and Voice settings page. | `settings/settingsSearch.ts` | Local or daemon speech-to-text transcription pipeline. |
| [ ] | `snapShots` | Electron-only SnapShots capture settings page. | `settings/settingsSearch.ts` | Desktop screenshot/capture workflow (Electron SnapShots is T3-specific). |
| [ ] | `promptSuggestions` | Labs "Suggest next prompt" setting. | `settings/LabsSettingsPanel.tsx` | Daemon prompt-suggestion generation (`subscribePromptSuggestion`). |
| [ ] | `textGeneration` | Custom text generation models and thread-title generator settings. | `settings/ProviderSettingsPanel.tsx`, `settings/SettingsPanels.tsx` | Text generator model listing and title-generation backend (`listTextGeneratorModels`). |
| [ ] | `advancedDiagnostics` | T3 Server trace diagnostics, host resource telemetry, and OTLP export in Diagnostics (keeps clean `EnvironmentHealthPanel`). | `settings/DiagnosticsSettings.tsx` | Daemon trace/resource telemetry and OTLP export endpoints. |

Redirects: `/workflows`, `/pull-requests`, `/issues` and `/welcome` go to `/`. Hidden settings pages (Browser, Devices, Scheduled tasks, Source control & issues, Worktrees, Environments, Sharing & access) go to Settings → General (`routes/_chat.settings.tsx`).

## Shown, but fail with "isn't available in KingsCode yet"

These have no flag yet. They are still visible and show an error when used. Each needs either the daemon work or a flag to hide it.

| Status | Feature | Notes |
| --- | --- | --- |
| [x] | Embedded terminal, and project actions that run in it | Wired via `crates/pty` (`portable-pty`), binary WebSocket transport, and `terminal.*` / `subscribeTerminalMetadata`. |
| [x] | Viewing and saving project files | Wired via `cap-std`/`dunce` confined `workspace.read_file` / `workspace.write_file`. |
| [x] | Project file and content search | Wired via `workspace.search_entries` and `workspace.search_contents` (`ignore`/`regex`). |
| [x] | Message attachments | Wired via SQLite `blobs` + atomic `BlobStore`, `/api/attachments/*` & `/api/assets/*`, and base64 `image` ContentBlocks. |
| [x] | Thread search and find in thread | Wired via `thread.search_messages`, `orchestration.searchThreads`, `orchestration.searchThread`, and `orchestration.searchThreadStream`. |
| [x] | Archived threads list | Wired via `orchestration.getArchivedShellSnapshot`. |
| [x] | Saving and removing keyboard shortcuts | Wired via `system.keybindings_get` / `system.keybindings_set`, `server.upsertKeybinding`, and `server.removeKeybinding`. |
| [x] | Diagnostics page | Clean `EnvironmentHealthPanel` shown in `DiagnosticsSettings.tsx` with T3-only telemetry/OTLP gated behind `KINGSCODE_SUPPORTS.advancedDiagnostics`. |
| [x] | Starting a thread without a project | Wired via `project.ensure_scratch` and `projects.ensureScratch` (with `scratchWorkspaceRoot`). |
| [x] | Thread actions other than create/rename/archive/delete/send/interrupt/approve | `thread.model-selection.set` persists via `thread.update_model`, and unsupported `dispatchCommand` command types now fail explicitly with `"isn't available in KingsCode yet."` (UI-local watermark/mode toggles remain quiet). |

Maybe unsupported, not reviewed yet: the `/guest` and `/connect-agent` routes.

## Excluded assets

These are not in the public repository because they have no open-source license (see [NOTICE.md](../NOTICE.md)). They are git-ignored and kept only in local checkouts.

| Status | Asset | Effect | To restore |
| --- | --- | --- | --- |
| [ ] | Apple 3D device models (`apps/web/src/components/device/models/*.glb`) | No 3D device frame; `deviceModels.ts` loads models only if they are present. | Commission or license original device models. |
| [ ] | `@cursor/sdk` patch (`patches/@cursor__sdk@1.5.0.patch`) | Removed from `pnpm-workspace.yaml` and the lockfile. The Cursor provider can't run in KingsCode anyway. | Only needed if KingsCode ever runs the Cursor SDK. |

## Remaining T3 references

Some of these may need KingsCode replacements before going public. All are kept on purpose for now:

- **Links to T3's hosted services:** `app.t3.codes` sign-in and cloud links, the `t3.codes/schema/t3.json` project file schema URL.
- **T3 tooling and storage names:** the `t3` CLI commands, `~/.t3` storage paths, and `T3_*` / `T3CODE_*` environment variables.
- **Deep links:** shared code still builds `t3code://` links (pairing, prompts, Codex sign-in), but the desktop app registers `kingscode://`.
- **Help links:** these point to `pingdotgg/t3code`.
