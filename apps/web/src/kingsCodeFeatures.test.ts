import { describe, expect, it } from "vite-plus/test";

import { isKeybindingCommandOffered } from "./components/settings/KeybindingsSettings.logic";
import { searchSettings, settingsNavGroups } from "./components/settings/settingsSearch";
import { KINGSCODE_SUPPORTS } from "./kingsCodeFeatures";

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
      "/settings/projects",
      "/settings/worktrees",
      "/settings/maintenance",
      "/settings/labs",
      "/settings/about",
      "/settings/archived",
    ]);
  });

  it("keeps unsupported pages and rows out of settings search while showing worktrees", () => {
    const hiddenIds = [
      "scheduled-tasks",
      "mobile-app",
      "guest-links",
      "workflows-beta",
      "prompt-suggestions-beta",
      "text-generators",
      "response-streaming",
      "telemetry-export",
      "voice-microphone",
      "snap-shot-enabled",
    ];
    const foundIds = [
      "scheduled tasks",
      "mobile app",
      "guest",
      "workflows",
      "suggest next prompt",
      "text generators",
      "response streaming",
      "opentelemetry export",
      "microphone",
      "snapshots",
    ]
      .flatMap((query) => searchSettings(query))
      .map((item) => item.id);

    expect(foundIds.filter((id) => hiddenIds.includes(id))).toEqual([]);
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

  it("offers pull request checkout without un-hiding the pull request pages", () => {
    expect(KINGSCODE_SUPPORTS.pullRequestCheckout).toBe(true);
    expect(KINGSCODE_SUPPORTS.sourceControlClone).toBe(true);
    expect(KINGSCODE_SUPPORTS.pullRequests).toBe(false);
  });

  it("keeps settings rows that the daemon cannot back out of search", () => {
    const hiddenIds = [
      "project-repositories",
      "project-grouping",
      "worktree-branch-naming",
      "worktree-submodules",
      "storage-delete-now",
      "storage-worktree-keep-when",
      "storage-artifacts",
      "storage-worktrees-location",
      "keep-awake-while-agents-work",
      "continue-threads-after-server-update",
      "background-activity",
      "git-fetch-interval",
      "provider-health-check-interval",
      "side-thread-open-target",
      "html-preview-width",
      "update-track",
      "privacy-policy",
      "quit-confirmation",
      "skills-in-slash-menu",
    ];
    const foundIds = [
      "repositories",
      "project grouping",
      "branch naming",
      "submodules",
      "delete now",
      "keep worktrees",
      "artifacts and logs",
      "worktree location",
      "keep awake",
      "continue threads",
      "background activity",
      "git fetch interval",
      "provider health",
      "auto-settle inactive",
      "days before auto-settle",
      "side chats",
      "html preview width",
      "update track",
      "privacy policy",
      "quit shortcut",
      "skills in slash menu",
    ].flatMap((query) => searchSettings(query));
    const ids = foundIds.map((item) => item.id);

    expect(ids.filter((id) => hiddenIds.includes(id))).toEqual([]);
    expect(KINGSCODE_SUPPORTS.projectRepositories).toBe(false);
    expect(isKeybindingCommandOffered("preview.toggle")).toBe(false);
    expect(isKeybindingCommandOffered("composer.dictation")).toBe(false);
    expect(isKeybindingCommandOffered("thread.steerQueuedMessage")).toBe(true);
  });

  it("enables the welcome setup page and keeps its About settings search entry", () => {
    expect(KINGSCODE_SUPPORTS.welcomeSetup).toBe(true);
    expect(searchSettings("welcome page").some((item) => item.id === "welcome-page")).toBe(true);
  });
});
