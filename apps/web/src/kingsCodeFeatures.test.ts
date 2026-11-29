import { describe, expect, it } from "vite-plus/test";

import { searchSettings, settingsNavGroups } from "./components/settings/settingsSearch";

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
      "text-generation-model",
      "thread-title-instructions",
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
      "text generation model",
      "thread title instructions",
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
    expect(searchSettings("worktree").some((item) => item.id === "storage-worktrees")).toBe(true);
  });
});
