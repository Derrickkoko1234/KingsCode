import type { EnvHealth } from "@kingscode/protocol";
import { beforeEach, expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";

const mockState = vi.hoisted(() => ({
  daemonActive: true,
  request: vi.fn(),
}));

vi.mock("@kingscode/client/daemonBootstrap", () => ({
  isKingsCodeDaemonActive: () => mockState.daemonActive,
}));

vi.mock("../../client/webDaemonClient", () => ({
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
    anthropicBaseUrl: null,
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

it("renders Timed out, Error, Outdated, Warning, Not found, Ready badges and displays path alongside error", async () => {
  const health: EnvHealth = {
    loginShell: "cmd.exe",
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: {
      name: "Git",
      command: "git",
      found: true,
      path: "C:\\Git\\git.exe",
      version: "2.25.0",
      meetsMinimum: false,
      error: "Git >= 2.26 is required for safe worktree and checkpoint operations.",
    },
    claude: {
      name: "Claude Code",
      command: "claude",
      found: true,
      path: "C:\\npm\\claude.cmd",
      version: null,
      meetsMinimum: true,
      error: "timed out running 'claude --version'",
    },
    gh: {
      name: "GitHub CLI",
      command: "gh",
      found: false,
      path: null,
      version: null,
      meetsMinimum: false,
      error: "'gh' was not found on PATH",
    },
    node: {
      name: "Node.js",
      command: "node",
      found: true,
      path: "C:\\nodejs\\node.exe",
      version: "v22.0.0",
      meetsMinimum: true,
      error: null,
    },
    acpAgents: [
      {
        name: "OpenCode",
        command: "opencode",
        found: true,
        path: "C:\\npm\\opencode.cmd",
        version: null,
        meetsMinimum: false,
        error: "'opencode' at 'C:\\npm\\opencode.cmd' is not a valid Windows executable",
      },
      {
        name: "Custom Agent",
        command: "custom-agent",
        found: true,
        path: "C:\\bin\\custom-agent.exe",
        version: "1.0.0",
        meetsMinimum: true,
        error: "Non-fatal probe warning",
      },
    ],
    configuredAgents: [],
    anthropicApiKeySet: false,
    anthropicBaseUrl: null,
    warnings: [],
    claudeSettingsSources: [],
  };

  mockState.request.mockResolvedValue(health);

  await using screen = await render(<EnvironmentHealthPanel />);

  await expect.element(screen.getByText("Outdated")).toBeVisible();
  await expect.element(screen.getByText("C:\\Git\\git.exe")).toBeVisible();
  await expect
    .element(
      screen.getByText("Git >= 2.26 is required for safe worktree and checkpoint operations."),
    )
    .toBeVisible();

  await expect.element(screen.getByText("Timed out")).toBeVisible();
  await expect.element(screen.getByText("C:\\npm\\claude.cmd")).toBeVisible();
  await expect.element(screen.getByText("timed out running 'claude --version'")).toBeVisible();

  await expect.element(screen.getByText("Not found")).toBeVisible();
  await expect.element(screen.getByText("'gh' was not found on PATH")).toBeVisible();

  await expect.element(screen.getByText("Ready")).toBeVisible();
  await expect.element(screen.getByText("C:\\nodejs\\node.exe")).toBeVisible();

  await expect.element(screen.getByText("Error")).toBeVisible();
  await expect.element(screen.getByText("C:\\npm\\opencode.cmd")).toBeVisible();
  await expect
    .element(
      screen.getByText("'opencode' at 'C:\\npm\\opencode.cmd' is not a valid Windows executable"),
    )
    .toBeVisible();

  await expect.element(screen.getByText("Warning")).toBeVisible();
  await expect.element(screen.getByText("C:\\bin\\custom-agent.exe")).toBeVisible();
  await expect.element(screen.getByText("Non-fatal probe warning")).toBeVisible();
});

it("warns when ANTHROPIC_BASE_URL sends Claude Code to another host", async () => {
  const tool = (name: string, command: string) => ({
    name,
    command,
    found: true,
    path: `/usr/bin/${command}`,
    version: "1.0.0",
    meetsMinimum: true,
    error: null,
  });
  const health: EnvHealth = {
    loginShell: "/bin/zsh",
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: tool("Git", "git"),
    claude: tool("Claude Code", "claude"),
    gh: tool("GitHub CLI", "gh"),
    node: tool("Node.js", "node"),
    acpAgents: [],
    configuredAgents: [],
    anthropicApiKeySet: false,
    anthropicBaseUrl: { host: "proxy.example.com", source: "user" },
    warnings: [],
    claudeSettingsSources: [],
  };

  mockState.request.mockResolvedValue(health);

  await using screen = await render(<EnvironmentHealthPanel />);

  await expect
    .element(screen.getByText("Claude Code is sending requests to proxy.example.com"))
    .toBeVisible();
  await expect.element(screen.getByText(/set in ~\/\.claude\/settings\.json/)).toBeVisible();
});
