# KingsCode UI Audit Issues

- **Audit date:** 2026-11-30
- **Audited against commit:** `7cb9f6bb111ef5bdab7d729ad780a9fca87f460e` (`7cb9f6b` on `main`)
- **Note:** Local-only working checklist of UI controls found to be broken, silent, partial, or stubbed during the static source audit. **Do not stage, commit, or push this file.**

> **What already works (verified via static source trace):** Core chat (send, queue/steer, edit/rollback, fork, attachments, approvals/questions), terminal, diff/git actions, sidebar organization (pin/settle/snooze/archive/delete/search), `/usage`, onboarding (`/welcome` via `KingsCodeWelcomePage`), and most Appearance/Diffs/Keybindings controls are wired. Hidden T3-only pages (**Connections, Access, Voice, Snap-shot, Scheduled tasks, Secrets, Source control, Integrations, Browser, Devices**) are gated and redirect cleanly.

---

## Tier 1 — Data Loss & Broken Everyday Flows (Fix First)

- [ ] **1. Project-scoped settings overrides & Model favorite / hide / reorder (`DATA LOSS / ERRORS / SILENT`)**
  - **Locations:** `apps/web/src/components/settings/scopedSettings.ts:248`, `apps/web/src/components/settings/ProviderSettingsPanel.tsx:1499`, `apps/web/src/client/kingsCodeAdapter.ts:7043`, `packages/shared/src/serverSettings.ts:386`
  - **What happens:** `serverUpdateSettings` does a shallow `{ ...cachedServerSettings, ...otherSettings }` (`kingsCodeAdapter.ts:7043`) instead of running `applyServerSettingsPatch` (`serverSettings.ts:386`). Saving a project override **erases every other project's overrides**; clearing a project's last override sends `null` and fails encode; `setModelFavorites` / `setModelsHidden` / `setProviderModelOrder` are silently dropped.
  - **Recommended action:** Fix — route patches through `applyServerSettingsPatch` in the adapter.

- [ ] **2. Switch / create branch on a started thread (`ERRORS`)**
  - **Locations:** `apps/web/src/components/BranchToolbarBranchSelector.tsx:227`, `apps/web/src/components/GitActionsControl.tsx:2085`, `apps/web/src/client/kingsCodeAdapter.ts:5509`
  - **What happens:** Git checkout succeeds on disk, then `thread.metadata.update` throws `"Updating that thread metadata isn't available in KingsCode yet."` when `branch` or `worktreePath` is passed (`kingsCodeAdapter.ts:5509`).
  - **Recommended action:** Fix — persist `branch` / `worktreePath` updates in the daemon.

- [ ] **3. Settings → General → Thread notifications (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/NotificationSettings.tsx`, `apps/web/src/client/kingsCodeAdapter.ts:5890`, `apps/web/src/bridge/installTauriDesktopBridge.ts:276`
  - **What happens:** The adapter unconditionally calls `notifyIfUnfocused` on approvals, questions, failures, and completed turns (`kingsCodeAdapter.ts:5890`, `installTauriDesktopBridge.ts:276`), ignoring `"Off"` / `"Sound only"` and risking duplicate notifications. Tauri's `window.Notification` shim also prevents click-to-open from attaching.
  - **Recommended action:** Fix — remove `notifyIfUnfocused` in the adapter so `ThreadNotificationCoordinator` owns notifications; wire click-to-focus separately.

- [ ] **4. "Mark unread" in Sidebar, Chat header, and Command Palette (`SILENT`)**
  - **Locations:** `apps/web/src/components/Sidebar.tsx:2891`, `apps/web/src/components/chat/ChatHeader.tsx:203`, `apps/web/src/components/CommandPaletteThreadActions.tsx:66`, `apps/web/src/hooks/useThreadActions.ts:238`, `apps/web/src/client/kingsCodeAdapter.ts:5630`
  - **What happens:** Skips local unread state when server config is loaded (`useThreadActions.ts:238`) and sends `thread.mark-unread`, which the adapter swallows as a `{ sequence: 0 }` no-op (`kingsCodeAdapter.ts:5630`).
  - **Recommended action:** Fix — persist read watermarks in daemon, or fall back to `markThreadUnreadLocal`.

- [ ] **5. Thread `@`-mention / drag-drop & Message `"Reply"` / `"Cite"` (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/chat/useComposerMenuItems.ts:215`, `apps/web/src/components/chat/TimelineAssistantRows.tsx:236`, `apps/web/src/components/chat/AssistantSelectionToolbar.tsx:188`, `packages/shared/src/composerContextReferences.ts:397`, `packages/shared/src/composerContextReferences.ts:413`
  - **What happens:** Both inject prompt instructions telling the agent to call `t3_thread_read(...)` (`composerContextReferences.ts:397`, `:413`), a T3 MCP tool KingsCode agents don't have. `@`-mentioned threads give the agent no history; Reply/Cite only pass the short snippet. (Unlisted thread chips also hit `getThreadTitles` empty `{}` in `apps/web/src/client/kingsCodeUnsupported.ts:154`.)
  - **Recommended action:** Fix — inline referenced text in the prompt payload (or expose `t3_thread_read`), or hide thread `@`-mentions.

- [ ] **6. Providers → `"Update now"` / `"Update all"` & Maintenance → `"Provider update checks"` (`PARTIAL / SILENT`)**
  - **Locations:** `apps/web/src/components/settings/ProviderSettingsPanel.tsx:1057`, `apps/web/src/components/settings/ProviderInstanceCard.tsx:1046`, `apps/web/src/components/settings/SettingsPanels.tsx:2417`, `apps/web/src/client/kingsCodeAdapter.ts:1754`, `apps/web/src/components/ProviderUpdateLaunchNotification.logic.ts:167`, `apps/web/src/client/kingsCodeAdapter.ts:4910`
  - **What happens:** Two bugs from the Providers change:
    1. `updateCommand: null` (`kingsCodeAdapter.ts:1754`) fails `updateCommand !== null` in `ProviderUpdateLaunchNotification.logic.ts:167` and `:177`, hiding both `"Update now"` and `"Update all"` (only `ManagedProviderInstallRow`'s `Update` button works).
    2. `refreshManagedVersions` (`kingsCodeAdapter.ts:4910`) still runs when `enableProviderUpdateChecks` is turned off.
  - **Recommended action:** Fix both in the adapter / candidate logic.

- [ ] **7. Providers → Add provider dialog & local ACP `ACP source` select (`SILENT / ERRORS`)**
  - **Locations:** `apps/web/src/components/settings/AddProviderInstanceDialog.tsx:501`, `apps/web/src/components/settings/AddCodexAccountDialog.tsx:57`, `apps/web/src/components/settings/AcpRegistrySearchStep.tsx:78`, `apps/web/src/components/settings/ProviderSettingsForm.tsx:289`, `apps/web/src/client/kingsCodeAdapter.ts:6981`, `apps/web/src/client/kingsCodeAdapter.ts:1319`
  - **What happens:**
    - **Codex → `"Continue with ChatGPT"`** (primary CTA) sends `patch.providerInstances` without `providerInstanceMutation`, which `kingsCodeAdapter.ts:6981` drops—hanging on `"Preparing managed setup."` (and its OAuth RPCs are unavailable).
    - **`Show more`** immediately errors on `searchAcpRegistry`, offers manual registry ACP (errors on save), and lists 6 unsupported drivers (`Cursor`, `Grok`, `fx`, `Kiro`, `Muse`, `Pi`) that fail on save (`kingsCodeAdapter.ts:1319`).
    - Switching a local ACP's `ACP source` to `"registry"` also errors on save.
  - **Recommended action:** Hide `Continue with ChatGPT`, ACP Registry search/manual entry, unsupported built-in drivers, and the `ACP source` switcher.

- [ ] **8. OS folder drag-and-drop onto Sidebar and Composer (`ERRORS / PARTIAL`)**
  - **Locations:** `apps/web/src/components/sidebar/SidebarFolderDrop.tsx:63`, `apps/web/src/components/chat/ChatComposer.tsx:2970`, `apps/web/src/bridge/installTauriDesktopBridge.ts:342`
  - **What happens:** `installTauriDesktopBridge.ts:342` stubs `getPathForFile: (file) => file.name`. Sidebar drops fail with `"Could not add ..."`; Composer drops insert `@<basename>` instead of the full path.
  - **Recommended action:** Fix via Tauri's native `onDragDropEvent`.

---

## Tier 2 — Prominent Broken / Inert UI

- [ ] **9. Worktrees → Branch naming (`mode`, `prefix`, `instructions`) & Worktree submodules (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/BranchNamingSettings.tsx:39`, `apps/web/src/components/settings/WorktreesSettings.tsx:73`, `crates/git/src/worktree.rs:616`
  - **What happens:** Saves to UI settings blob, but nothing reads it (daemon hardcodes `kc/<thread_id>/<short>` at `worktree.rs:616` and never handles submodules).
  - **Recommended action:** Implement in daemon/adapter or hide.

- [ ] **10. Command Palette → `"Restart agent session"` (`STUB`)**
  - **Locations:** `apps/web/src/components/CommandPalette.tsx:1596`, `apps/web/src/client/kingsCodeAdapter.ts:3873`, `apps/web/src/client/kingsCodeAdapter.ts:5778`
  - **What happens:** Adapter always returns `providerSessions: []` (`kingsCodeAdapter.ts:3873`), so `thread.runtime` is `null`; it skips `provider-session.detach` (which throws at `kingsCodeAdapter.ts:5778`) and shows a false-success toast `"Agent session will restart"`.
  - **Recommended action:** Fix (`provider-session.detach` + `providerSessions`) or hide.

- [ ] **11. Composer `$` / `/skill:` skills, Chat → `Skills in slash menu`, & Composer `#` PR trigger (`STUB / SILENT`)**
  - **Locations:** `apps/web/src/components/chat/useComposerMenuItems.ts:297`, `apps/web/src/components/settings/SettingsPanels.tsx:1326`, `apps/web/src/components/chat/useComposerMenuItems.ts:347`, `apps/web/src/client/kingsCodeAdapter.ts:1783`
  - **What happens:** Adapter hardcodes `skills: []` (`kingsCodeAdapter.ts:1783`), so skills menus are always empty. `#` always shows `"Pull requests are not available for this project."` even with `pullRequests: false`.
  - **Recommended action:** Hide `#` behind `KINGSCODE_SUPPORTS.pullRequests`; populate `skills` or hide `$` and the setting.

- [ ] **12. Dead external links (desktop): About → Privacy policy, View T3 Code, & License `"Project source"` (`ERRORS`)**
  - **Locations:** `apps/web/src/legalLinks.ts:1`, `apps/web/src/components/settings/SettingsPanels.tsx:2629`, `apps/web/src/components/settings/OpenSourceLicenses.tsx`, `apps/desktop/src-tauri/capabilities/default.json`
  - **What happens:** `PRIVACY_POLICY_URL` is `""` (its description also claims anonymous usage collection). Plain `<a target="_blank">` links fail under `tauri-plugin-opener` because `default.json` grants `opener:allow-open-url` without a URL scope (inferred from config).
  - **Recommended action:** Fix capability (`opener:allow-default-urls`); hide or populate Privacy policy.

- [ ] **13. Appearance → Add theme → Open VSX search/install & Choose files (`ERRORS / SILENT`)**
  - **Locations:** `apps/web/src/components/settings/ThemeImportDialog.tsx:325`, `apps/web/src/components/settings/ThemeImportDialog.tsx:441`, `apps/desktop/src-tauri/tauri.conf.json:15`, `apps/web/src/bridge/installTauriDesktopBridge.ts:499`
  - **What happens:** `connect-src` CSP (`tauri.conf.json:15`) blocks `https://open-vsx.org` on packaged desktop builds; `pickThemeFiles` is stubbed to `async () => null` (`installTauriDesktopBridge.ts:499`), bypassing the HTML `<input type="file">` fallback.
  - **Recommended action:** Fix `pickThemeFiles` (or remove the stub so `<input type="file">` works); proxy Open VSX / widen CSP or hide the tab.

- [ ] **14. Projects → `Project icon` & Automatic project favicons (`SILENT / STUB`)**
  - **Locations:** `apps/web/src/components/settings/ProjectSettingsPanel.tsx:715`, `apps/web/src/components/ProjectFavicon.tsx:87`, `apps/web/src/client/kingsCodeAdapter.ts:5200`, `apps/web/src/client/kingsCodeAdapter.ts:8432`
  - **What happens:** `handleProjectMutation` drops `faviconPath` / `projectIcon` (`kingsCodeAdapter.ts:5200`); `assetsCreateUrl` rejects `"project-favicon"` (`kingsCodeAdapter.ts:8432`).
  - **Recommended action:** Implement persistence + favicon URLs, or hide the row.

- [ ] **15. Projects → `Repositories` (`SILENT / STUB / ERRORS`)**
  - **Locations:** `apps/web/src/components/settings/ProjectRepositoriesSettings.tsx:57`, `apps/web/src/client/kingsCodeAdapter.ts:5200`
  - **What happens:** List is stubbed to `[]`, scan fails (`workspaceScanFolders` unavailable), and `Add folder` / `Remove` drop `trackFolders` / `untrackFolders` (`kingsCodeAdapter.ts:5200`).
  - **Recommended action:** Hide behind a separate flag from `worktrees` and filter from search.

- [ ] **16. Projects → `Actions` lifecycle hooks (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/ProjectActionsSettings.tsx:117`, `apps/web/src/components/projectScriptEditor.tsx:529`, `crates/daemon/src/git_rpc.rs:509`
  - **What happens:** Manual runs & keybindings work, but `runOnWorktreeCreate` / `waitForSetup` never sync to daemon `project.setup_script` (`git_rpc.rs:509`), `runOnSettle` / `stopOnSettle` have no runner, and `previewUrl` / `autoOpenPreview` are disabled.
  - **Recommended action:** Fix `setupScript` sync; hide settle/preview fields in the editor.

- [ ] **17. Threads → `Auto-settle inactive threads` & days (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:2152`, `crates/core/src/organize.rs:182`
  - **What happens:** Nothing runs a periodic timer to dispatch `auto_settle` (even though daemon `organize.rs` already supports the action at `organize.rs:182`).
  - **Recommended action:** Implement timer or hide.

- [ ] **18. Maintenance page & Worktrees → Cleanup (`SILENT / STUB / PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:2448`, `apps/web/src/components/settings/BackgroundActivitySettings.tsx:145`, `apps/web/src/components/settings/StorageSettings.tsx:915`, `apps/web/src/components/settings/StorageSettings.tsx:651`
  - **What happens:**
    - **Keep awake while agents work**, **Continue threads after restarts**, and the entire **Background activity** row + Advanced dialog (Git fetch interval, provider health interval—also under Providers → Advanced, power/idle monitors, 4 pause toggles) are all **SILENT**.
    - **Artifacts and logs** and **Worktree cleanup** show a broken `"Update the selected environments… or choose a machine"` notice with zero machines (**STUB**).
    - **View diagnostics** promises processes, resource use, and logs that the page doesn't have (**PARTIAL**).
  - **Recommended action:** Hide the inert rows/notices (or implement `Keep awake`), and update `View diagnostics` copy.

---

## Tier 3 — Secondary Settings & Navigation Polish

- [ ] **19. General → `Project grouping` (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:884`, `apps/web/src/client/kingsCodeAdapter.ts:1799`
  - **What happens:** Needs `repositoryIdentity`, which the adapter never populates (`repositoryIdentity: false` at `kingsCodeAdapter.ts:1799`).
  - **Recommended action:** Hide or send `repositoryIdentity`.

- [ ] **20. General → `Quit shortcut behavior` (desktop) (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:1096`, `apps/web/src/bridge/installTauriDesktopBridge.ts:524`, `apps/desktop/src-tauri/src/lib.rs:681`
  - **What happens:** `onQuitShortcut` is a no-op (`installTauriDesktopBridge.ts:524`); native Quit exits immediately (`lib.rs:681`).
  - **Recommended action:** Hide or implement in Tauri.

- [ ] **21. Keybindings → `Open keybindings.json` & commands for hidden features (`ERRORS / PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/KeybindingsSettings.tsx:1551`, `apps/web/src/components/settings/KeybindingsSettings.logic.ts:443`, `apps/desktop/src-tauri/src/editor.rs:21`
  - **What happens:** Bindings live in SQLite (no file exists) and `editor.rs:21` rejects paths outside registered workspaces; command list includes preview/dictation/PR commands.
  - **Recommended action:** Hide the button and filter commands by `KINGSCODE_SUPPORTS`.

- [ ] **22. About → `Update track` (desktop) (`STUB`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:370`, `apps/web/src/bridge/installTauriDesktopBridge.ts:538`
  - **What happens:** `serverGetNpmRelease` returns `null` and `setUpdateChannel` is a no-op (`installTauriDesktopBridge.ts:538`). _(Note: `Check for Updates` is intentionally disabled until the updater is configured.)_
  - **Recommended action:** Hide Update track.

- [ ] **23. Threads → `Text generation` effort/traits picker (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:2227`, `apps/web/src/client/kingsCodeAdapter.ts:933`, `apps/web/src/client/kingsCodeAdapter.ts:4698`
  - **What happens:** Model choice works, but `options` (effort/traits) are dropped in `kingsCodeAdapter.ts:933` and `:4698`.
  - **Recommended action:** Pass options or hide the traits picker.

- [ ] **24. Providers → Custom model `Edit name and options` (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/CustomModelEditor.tsx:40`, `apps/web/src/client/kingsCodeAdapter.ts:1482`
  - **What happens:** Display `name` works, but `modelsForAgent` overwrites custom `capabilities` with probed agent capabilities (`kingsCodeAdapter.ts:1482`).
  - **Recommended action:** Fix (`entry.capabilities ?? capabilities`).

- [ ] **25. Providers → `Compact idle threads` (`Before the cache expires`) (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:1862`
  - **What happens:** `"When you return"` and `"Never"` work for Claude; `"Before the cache expires (beta)"` has no background scheduler.
  - **Recommended action:** Hide that option.

- [ ] **26. Providers → Antigravity `Sign-in method` (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/ProviderSettingsForm.tsx:745`, `apps/web/src/client/kingsCodeAdapter.ts:4246`
  - **What happens:** Switches `GEMINI_API_KEY` vs `GOOGLE_API_KEY` when saving `apiKey`, but isn't passed to `agy` login/launch (`kingsCodeAdapter.ts:4246`).
  - **Recommended action:** Wire or clarify copy.

- [ ] **27. Chat → `Open subagents and side chats in` & `Screen reader window title` (desktop) (`SILENT`)**
  - **Locations:** `apps/web/src/components/settings/SettingsPanels.tsx:1419`, `apps/web/src/components/settings/SettingsPanels.tsx:1615`
  - **What happens:** No side chats or child subagent threads exist; `document.title` isn't synced to the Tauri native window title.
  - **Recommended action:** Hide (or wire `setTitle`).

- [ ] **28. Appearance → `HTML preview width` & `Thread details items` (`SILENT / PARTIAL`)**
  - **Locations:** `apps/web/src/components/settings/AppearanceSettingsPanel.tsx:305`, `apps/web/src/components/settings/ThreadDetailsItemsRow.tsx`
  - **What happens:** Nothing produces T3 `html_render` previews; `Thread details items` offers `Servers` (stubbed empty) and `Side chats` (unsupported).
  - **Recommended action:** Hide HTML preview width and drop `Servers`/`Side chats` from the menu.

- [ ] **29. Dead settings search results, links to hidden pages, & Diagnostics scope menus (`STUB / PARTIAL`)**
  - **Locations:** `apps/web/src/components/ThreadRouteView.tsx:250`, `apps/web/src/components/CommandPalette.tsx:1309`, `apps/web/src/components/settings/settingsLayout.tsx:662`
  - **What happens:** Settings search still surfaces `Delete now`, `Worktree location`, `Worktree cleanup`, `Keep worktrees with local changes`, `Artifacts and logs`, `Git fetch interval`, `Repositories`, and `Privacy policy`. `"Open Environments"` (`ThreadRouteView.tsx:250`) and Command Palette `"Connect an environment"` (`CommandPalette.tsx:1309`) route to hidden pages that redirect to General. Diagnostics renders unused Scope menus (`settingsLayout.tsx:662`).
  - **Recommended action:** Filter search IDs, gate buttons on `remoteAccess`, and mark Diagnostics device-only.

---

## Tier 4 — Edge-Case, Conditional & Tauri Bridge Stubs

- [ ] **Thread Details PR row (`PARTIAL`)**
  - **Locations:** `apps/web/src/components/BranchToolbarBranchSelector.tsx:926`, `apps/web/src/components/chat/ThreadDetailsPrRow.tsx:118`
  - **What happens:** When a branch has a PR, queries unavailable `pullRequestsDetail` (clicking still opens the browser, but checks/merge actions don't load).
  - **Recommended action:** Gate on `KINGSCODE_SUPPORTS.pullRequests`.

- [ ] **Codex `/feedback` slash command (`ERRORS`)**
  - **Locations:** `apps/web/src/components/chat/useComposerSend.ts:879`
  - **What happens:** Calls unavailable `providerUploadFeedback`.
  - **Recommended action:** Disable in `parseCodexFeedbackCommand`.

- [ ] **Tool-output images & macOS `.app` bundle icons (`SILENT`)**
  - **Locations:** `apps/web/src/client/kingsCodeAdapter.ts:8432` (called by `ChatMarkdownMedia.tsx:358`, `MarkdownFileLink.tsx:443`, `TimelineToolActivityIcon.tsx:138`)
  - **What happens:** `assetsCreateUrl` rejects `tool-output-image` and `native-app-icon` (`kingsCodeAdapter.ts:8432`), falling back to generic icons or broken images.
  - **Recommended action:** Handle `native-app-icon` / `tool-output-image` in `assetsCreateUrl` or skip minting URLs for them.

- [ ] **Tauri bridge stubs (`SILENT`)**
  - **Locations:** `apps/web/src/bridge/installTauriDesktopBridge.ts:508`
  - **What happens:** Outgoing native file drag (`startFileDrag`), `onMenuAction`, and `pasteAsText` are no-ops (`installTauriDesktopBridge.ts:508`).
  - **Recommended action:** Implement in Tauri bridge or disable capabilities.

- [ ] **Conditional error triggers (`ERRORS` — only reachable if a provider/daemon emits specific metadata)**
  - `AcpSessionManagementSection` `Log out` (`apps/web/src/components/settings/AcpSessionManagementSection.tsx:180`)
  - Antigravity `"Subagent work"` dialog (`apps/web/src/components/chat/NativeChildWorkDialog.tsx:63`)
  - Failed workspace-prep `"Retry"` (`prepared-run.retry` at `apps/web/src/client/kingsCodeAdapter.ts:5798`)
  - MCP `"Sign in"` & `McpAppFrame` (`apps/web/src/components/chat/McpSignInAction.tsx:53`, `apps/web/src/components/chat/McpAppFrame.tsx:161`)
  - Cross-machine thread drop (`apps/web/src/components/chat/ChatComposer.tsx:3140`)
  - Relationship `"Merge back"` / `"Stop"` (`apps/web/src/components/chat/ThreadRelationshipsControl.tsx:527`)
  - Unemitted V2 request cards: `SecretRequestCard`, `FeedbackRequestCard`, `LinkRequestCard` (`apps/web/src/components/chat/TimelineV2EventRow.tsx:29`), and `ResetCredits` (`apps/web/src/components/usage/UsageLimits.tsx:270`)

- [ ] **Minor copy gaps**
  - `OpenSourceLicenses` (`apps/web/src/components/settings/OpenSourceLicenses.tsx`) only lists web packages (not Rust crates)
  - Diffs → `Default file state` (`apps/web/src/components/settings/SettingsPanels.tsx:1775`) mentions the hidden PR tab

---

## Unverified Desktop Behaviors to Click-Test

_(This audit was a static source audit—nothing was clicked or run in a packaged Tauri build.)_

- [ ] **Download theme** (`apps/web/src/components/settings/ThemeSettings.tsx:81`) — uses blob `<a download>` with no explicit Tauri download handler; likely needs a save dialog.
- [ ] **Theme drag-and-drop** (`apps/web/src/components/settings/ThemeImportDialog.tsx:349`) — uses HTML drop while Tauri's native drag handler is not disabled.
- [ ] **Installed-font list** (`apps/web/src/components/settings/FontFamilyPicker.tsx:25`) — uses `queryLocalFonts`; check fallback in packaged WebKit.
- [ ] **Restore device defaults** (`apps/web/src/components/settings/SettingsPanels.tsx:716`) — sends a large mixed patch that also hits item #1 (`applyServerSettingsPatch`).
