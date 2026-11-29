import type { EnvHealth } from "@kingscode/protocol";
import { beforeEach, expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";

const mockState = vi.hoisted(() => ({
  daemonActive: true,
  request: vi.fn(),
}));

vi.mock("../../client/daemonBootstrap", () => ({
  isKingsCodeDaemonActive: () => mockState.daemonActive,
}));

vi.mock("../../client/daemonClient", () => ({
  getKingsCodeDaemonClient: () => ({
    request: mockState.request,
  }),
}));

import { EnvironmentHealthPanel } from "./EnvironmentHealthPanel";

beforeEach(() => {
  mockState.daemonActive = true;
  mockState.request.mockReset();
});

it("renders Claude Code settings sources with counts, rules, and hook events", async () => {
  const health: EnvHealth = {
    loginShell: "/bin/zsh",
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: {
      name: "Git",
      command: "git",
      found: true,
      path: "/usr/bin/git",
      version: "2.44.0",
      meetsMinimum: true,
      error: null,
    },
    claude: {
      name: "Claude Code",
      command: "claude",
      found: true,
      path: "/usr/local/bin/claude",
      version: "1.0.0",
      meetsMinimum: true,
      error: null,
    },
    gh: {
      name: "GitHub CLI",
      command: "gh",
      found: false,
      path: null,
      version: null,
      meetsMinimum: false,
      error: "Not found",
    },
    node: {
      name: "Node.js",
      command: "node",
      found: true,
      path: "/usr/local/bin/node",
      version: "22.0.0",
      meetsMinimum: true,
      error: null,
    },
    acpAgents: [],
    configuredAgents: [],
    anthropicApiKeySet: false,
    warnings: [],
    claudeSettingsSources: [
      {
        scope: "user",
        path: "/Users/test/.claude/settings.json",
        exists: true,
        allowRules: ["Bash(git status:*)"],
        denyRules: ["Bash(rm -rf:*)"],
        askRules: ["Bash(git push:*)"],
        hookEvents: ["PreToolUse"],
      },
      {
        scope: "project_local",
        path: "/repo/.claude/settings.local.json",
        exists: false,
        allowRules: [],
        denyRules: [],
        askRules: [],
        hookEvents: [],
      },
    ],
  };

  mockState.request.mockResolvedValue(health);

  await using screen = await render(<EnvironmentHealthPanel />);

  await expect.element(screen.getByText("Claude Code settings sources")).toBeVisible();
  await expect.element(screen.getByText("/Users/test/.claude/settings.json")).toBeVisible();
  await expect.element(screen.getByText("Bash(git status:*)")).toBeVisible();
  await expect.element(screen.getByText("Bash(rm -rf:*)")).toBeVisible();
  await expect.element(screen.getByText("Bash(git push:*)")).toBeVisible();
  await expect.element(screen.getByText("PreToolUse")).toBeVisible();
  await expect.element(screen.getByText("/repo/.claude/settings.local.json")).toBeVisible();
});
