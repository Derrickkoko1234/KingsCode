import { ProjectId, type ProjectScript } from "@t3tools/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  patchTouchesProjectScripts,
  projectSetupScriptUpdates,
  setupScriptForProject,
} from "./kingsCodeProjectSetup";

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
