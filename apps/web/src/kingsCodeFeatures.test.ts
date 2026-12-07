import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { isKeybindingCommandOffered } from "./components/settings/KeybindingsSettings.logic";
import {
  filterAvailableSettingsSearchItems,
  searchSettings,
  settingsForThisPlatform,
  settingsNavGroups,
} from "./components/settings/settingsSearch";
import { KINGSCODE_SUPPORTS } from "./kingsCodeFeatures";

describe("SSH feature gating", () => {
  afterEach(() => vi.unstubAllGlobals());

  it.each([
    ["macOS Tauri", true, "darwin", true],
    ["Linux Tauri", true, "linux", true],
    ["Windows Tauri", true, "win32", false],
    ["Unknown Tauri platform", true, "unknown", false],
    ["Tauri before bridge installation", true, undefined, false],
    ["Browser", false, undefined, false],
    ["Browser with a desktop shim", false, "darwin", false],
  ])("gates SSH in %s", (_name, isTauri, platform, enabled) => {
    vi.stubGlobal("window", {
      ...(isTauri ? { __TAURI_INTERNALS__: {} } : {}),
      ...(platform ? { desktopBridge: { getClientPlatform: () => platform } } : {}),
    });
    expect(KINGSCODE_SUPPORTS.sshEnvironments).toBe(enabled);
  });
});

describe("KingsCode feature gating", () => {
  it("leaves unsupported settings pages out of the sidebar, with no empty groups", () => {
    const groups = settingsNavGroups(false);

    expect(groups.every((group) => group.paths.length > 0)).toBe(true);
    expect(groups.flatMap((group) => group.paths)).toEqual([
      "/settings/general",
      "/settings/appearance",
      "/settings/chat",
      "/settings/diffs",
      "/settings/keybindings",
      "/settings/providers",
      "/settings/threads",
      "/settings/browser",
      "/settings/scheduled-tasks",
      "/settings/automations",
      "/settings/projects",
      "/settings/source-control",
      "/settings/worktrees",
      "/settings/connections",
      "/settings/access",
      "/settings/maintenance",
      "/settings/labs",
      "/settings/about",
      "/settings/archived",
    ]);
  });

  it("keeps unsupported pages and rows out of settings search while showing worktrees", () => {
    const hiddenIds = [
      "mobile-app",
      "guest-links",
      "text-generators",
      "response-streaming",
      "telemetry-export",
      "voice-microphone",
      "snap-shot-enabled",
    ];
    const foundIds = [
      "mobile app",
      "guest",
      "text generators",
      "response streaming",
      "opentelemetry export",
      "microphone",
      "snapshots",
    ]
      .flatMap((query) => searchSettings(query))
      .map((item) => item.id);

    expect(foundIds.filter((id) => hiddenIds.includes(id))).toEqual([]);
    // Prompt suggestions and HTML preview width are now backed by the daemon.
    expect(KINGSCODE_SUPPORTS.promptSuggestions).toBe(true);
    expect(KINGSCODE_SUPPORTS.htmlPreviewWidth).toBe(true);
    expect(
      searchSettings("suggest next prompt").some((item) => item.id === "prompt-suggestions-beta"),
    ).toBe(true);
    expect(
      searchSettings("html preview width").some((item) => item.id === "html-preview-width"),
    ).toBe(true);
    // Scheduling is on: its page and the workflows labs switch are searchable.
    expect(searchSettings("scheduled tasks").some((item) => item.id === "scheduled-tasks")).toBe(
      true,
    );
    expect(searchSettings("workflows").some((item) => item.id === "workflows-beta")).toBe(true);
    expect(searchSettings("providers").some((item) => item.id === "providers")).toBe(true);
    expect(searchSettings("workspace").some((item) => item.id === "new-threads")).toBe(true);
    expect(searchSettings("worktree").some((item) => item.id === "start-from-origin")).toBe(true);
  });

  it("enables text generation model and thread title instructions while keeping custom generators hidden", () => {
    expect(KINGSCODE_SUPPORTS.textGeneration).toBe(true);
    expect(KINGSCODE_SUPPORTS.customTextGenerators).toBe(false);
    expect(KINGSCODE_SUPPORTS.responseStreaming).toBe(false);
    expect(
      searchSettings("text generation model").some((item) => item.id === "text-generation-model"),
    ).toBe(true);
    expect(
      searchSettings("thread title instructions").some(
        (item) => item.id === "thread-title-instructions",
      ),
    ).toBe(true);
  });

  it("offers the pull request pages, checkout and source control clone", () => {
    expect(KINGSCODE_SUPPORTS.pullRequestCheckout).toBe(true);
    expect(KINGSCODE_SUPPORTS.sourceControlClone).toBe(true);
    expect(KINGSCODE_SUPPORTS.pullRequests).toBe(true);
  });

  it("offers restored settings rows in search", () => {
    const restored: ReadonlyArray<readonly [string, string]> = [
      ["project grouping", "project-grouping"],
      ["side chats", "side-thread-open-target"],
      ["branch naming", "worktree-branch-naming"],
      ["submodules", "worktree-submodules"],
      ["keep awake", "keep-awake-while-agents-work"],
      ["repositories", "project-repositories"],
      ["skills in slash menu", "skills-in-slash-menu"],
      ["delete now", "storage-delete-now"],
      ["keep worktrees", "storage-worktree-keep-when"],
      ["worktree location", "storage-worktrees-location"],
      ["continue threads", "continue-threads-after-server-update"],
      ["background activity", "background-activity"],
    ];
    for (const [query, id] of restored) {
      expect(searchSettings(query).some((item) => item.id === id)).toBe(true);
    }
  });

  it("keeps settings rows that the daemon cannot back out of search", () => {
    const hiddenIds = [
      "privacy-policy",
      "simlock-hosts",
      "agent-browser-access",
      "browser-recording-frame-rate",
      "browser-auto-show-floating-preview",
    ];
    const foundIds = [
      "auto-settle inactive",
      "days before auto-settle",
      "privacy policy",
      "simlock",
      "agent browser access",
      "recording frame rate",
      "floating preview",
    ].flatMap((query) => searchSettings(query));
    const ids = foundIds.map((item) => item.id);

    expect(ids.filter((id) => hiddenIds.includes(id))).toEqual([]);
    expect(KINGSCODE_SUPPORTS.projectRepositories).toBe(true);
    expect(KINGSCODE_SUPPORTS.preview).toBe(true);
    expect(KINGSCODE_SUPPORTS.previewElementPicker).toBe(true);
    expect(KINGSCODE_SUPPORTS.voice).toBe(false);
    expect(KINGSCODE_SUPPORTS.devices).toBe(false);
    expect(searchSettings("browser profiles").some((item) => item.id === "browser-profiles")).toBe(
      true,
    );
    expect(searchSettings("open links in").some((item) => item.id === "browser-link-target")).toBe(
      true,
    );
    expect(isKeybindingCommandOffered("preview.toggle")).toBe(true);
    expect(isKeybindingCommandOffered("preview.find")).toBe(false);
    expect(isKeybindingCommandOffered("composer.dictation")).toBe(false);
    expect(isKeybindingCommandOffered("thread.steerQueuedMessage")).toBe(true);
  });

  it("offers resuming and snoozing limited threads while keeping the usage limit hubs hidden", () => {
    expect(KINGSCODE_SUPPORTS.usageLimitRecovery).toBe(true);
    expect(KINGSCODE_SUPPORTS.usageLimitExtras).toBe(false);
    for (const [query, id] of [
      ["resume after usage limits", "auto-resume-limited-threads"],
      ["snooze until limits reset", "snooze-limited-threads"],
    ] as const) {
      expect(searchSettings(query).some((item) => item.id === id)).toBe(true);
    }
    expect(searchSettings("usage providers").some((item) => item.id === "usage-providers")).toBe(
      false,
    );
  });

  it("shows secret request cards and subagents without the other native agent extras", () => {
    expect(KINGSCODE_SUPPORTS.agentSecretRequests).toBe(true);
    expect(KINGSCODE_SUPPORTS.subagents).toBe(true);
    expect(KINGSCODE_SUPPORTS.nativeAgentExtras).toBe(false);
  });

  it("enables the welcome setup page and keeps its About settings search entry", () => {
    expect(KINGSCODE_SUPPORTS.welcomeSetup).toBe(true);
    expect(searchSettings("welcome page").some((item) => item.id === "welcome-page")).toBe(true);
  });

  it("enables serverless remote access while hiding cloud relay, guest links, peer links, and mobile app promos", () => {
    expect(KINGSCODE_SUPPORTS.remoteAccess).toBe(true);
    expect(KINGSCODE_SUPPORTS.cloudRelay).toBe(false);
    expect(KINGSCODE_SUPPORTS.guestLinks).toBe(false);
    expect(KINGSCODE_SUPPORTS.peerLinks).toBe(false);
    expect(KINGSCODE_SUPPORTS.mobileApp).toBe(false);

    // Even if cloud config and peer-link hosts were reported available, disabled flags keep them
    // out of both Settings search and the Command Palette's settings items.
    const available = filterAvailableSettingsSearchItems({
      hasCloudPublicConfig: true,
      hasEnvironment: true,
      hasProviderSettingsEnvironment: true,
      canManageLocalBackend: true,
      isWslSettingsRowVisible: false,
      hasThreadAutoSettlement: false,
      managedTunnelActive: true,
      hasPeerLinkHost: true,
      hasPrimaryEnvironment: true,
    });
    const paletteSettingsIds = new Set(settingsForThisPlatform(available).map((item) => item.id));

    expect(paletteSettingsIds.has("remote-environments")).toBe(true);
    expect(paletteSettingsIds.has("connections-environment")).toBe(true);
    expect(paletteSettingsIds.has("network-access")).toBe(true);

    for (const hiddenId of [
      "t3-connect",
      "connect-device-approval",
      "hold-webhooks-while-offline",
      "publish-agent-activity",
      "guest-links",
      "linked-environments",
      "linked-environments-beta",
      "mobile-app",
    ]) {
      expect(paletteSettingsIds.has(hiddenId), hiddenId).toBe(false);
    }

    // Command Palette gates "Use KingsCode in another app (MCP)" on cloudRelay (off) while
    // keeping "Connect an environment" available under remoteAccess (on).
    const paletteSource = readFileSync(
      new URL("./components/CommandPalette.tsx", import.meta.url),
      "utf8",
    );
    expect(paletteSource).toContain(
      'if (KINGSCODE_SUPPORTS.cloudRelay) {\n    actionItems.push({\n      kind: "action",\n      value: "action:use-in-another-app"',
    );
    expect(paletteSource).toContain("if (!KINGSCODE_SUPPORTS.remoteAccess) return [];");
  });
});
