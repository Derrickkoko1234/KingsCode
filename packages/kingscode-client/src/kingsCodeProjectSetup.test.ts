import { DEFAULT_SERVER_SETTINGS, ProjectId, type ProjectScript } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  patchTouchesProjectScripts,
  projectSetupScriptUpdates,
  projectWaitsForSetup,
  settleActionsForProject,
  settleActionTerminalId,
  setupScriptForProject,
} from "./kingsCodeProjectSetup.ts";

const script = (id: string, command: string, runOnWorktreeCreate: boolean): ProjectScript => ({
  id,
  name: id,
  command,
  icon: "play",
  runOnWorktreeCreate,
});

const projectId = ProjectId.make("p1");
const settings = (overrides: Record<string, unknown> = {}, defaults: ProjectScript[] = []) =>
  ({
    defaultProjectScripts: defaults,
    projectSettingsOverrides: overrides,
    projectScriptOverrides: {},
    projectSettingsFolded: true,
  }) as never;

describe("setupScriptForProject", () => {
  it("joins the run-on-worktree-creation commands of the project's override", () => {
    const next = settings({
      p1: {
        defaultProjectScripts: [
          script("a", "pnpm install", true),
          script("b", "pnpm test", false),
          script("c", "cp .env.example .env", true),
        ],
      },
    });
    expect(setupScriptForProject(next, { id: projectId, scripts: [] })).toBe(
      "pnpm install\ncp .env.example .env",
    );
  });

  it("is empty when no action runs on creation", () => {
    const next = settings({ p1: { defaultProjectScripts: [script("b", "pnpm test", false)] } });
    expect(setupScriptForProject(next, { id: projectId, scripts: [] })).toBe("");
  });
});

describe("projectSetupScriptUpdates", () => {
  it("lists only the projects whose daemon script differs, clearing it when none is marked", () => {
    const next = settings({
      p1: { defaultProjectScripts: [script("a", "make setup", true)] },
      p2: { defaultProjectScripts: [] },
    });
    expect(
      projectSetupScriptUpdates(next, [
        { id: projectId, scripts: [], setupScript: null },
        { id: ProjectId.make("p2"), scripts: [], setupScript: "old" },
        { id: ProjectId.make("p3"), scripts: [], setupScript: "" },
      ]),
    ).toEqual([
      { projectId, setupScript: "make setup" },
      { projectId: "p2", setupScript: "" },
    ]);
  });

  it("leaves a project alone when its setup script already matches", () => {
    const next = settings({ p1: { defaultProjectScripts: [script("a", "make setup", true)] } });
    expect(
      projectSetupScriptUpdates(next, [{ id: projectId, scripts: [], setupScript: "make setup" }]),
    ).toEqual([]);
  });
});

describe("patchTouchesProjectScripts", () => {
  it("recognizes the settings that hold actions", () => {
    expect(patchTouchesProjectScripts({ defaultProjectScripts: [] })).toBe(true);
    expect(patchTouchesProjectScripts({ projectSettingsOverrides: {} })).toBe(true);
    expect(patchTouchesProjectScripts({ theme: "dark" })).toBe(false);
    expect(patchTouchesProjectScripts(undefined)).toBe(false);
  });
});

describe("settle actions and setup waits", () => {
  const project = {
    id: ProjectId.make("p1"),
    scripts: [
      {
        id: "setup",
        name: "Setup",
        command: "pnpm i",
        icon: "configure" as const,
        runOnWorktreeCreate: true,
        async: false,
      },
      {
        id: "cleanup",
        name: "Cleanup",
        command: "docker compose down",
        icon: "play" as const,
        runOnWorktreeCreate: false,
        runOnSettle: true,
      },
    ],
  };

  it("waits for setup only when an action asks for it", () => {
    expect(projectWaitsForSetup(DEFAULT_SERVER_SETTINGS, project)).toBe(true);
    expect(
      projectWaitsForSetup(DEFAULT_SERVER_SETTINGS, {
        ...project,
        scripts: project.scripts.map((script) => ({ ...script, async: undefined })),
      }),
    ).toBe(false);
  });

  it("lists the actions that run when a thread settles", () => {
    expect(settleActionsForProject(DEFAULT_SERVER_SETTINGS, project).map((s) => s.id)).toEqual([
      "cleanup",
    ]);
    expect(settleActionTerminalId("cleanup")).toBe("settle-cleanup");
  });
});
