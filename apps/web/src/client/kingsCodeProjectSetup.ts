import type { ProjectId, ProjectScript } from "@t3tools/contracts";
import { resolveProjectScripts } from "@t3tools/shared/projectScripts";

/** Settings that decide which actions run when a worktree is created. */
export const PROJECT_SCRIPT_SETTING_KEYS = [
  "defaultProjectScripts",
  "projectSettingsOverrides",
  "projectScriptOverrides",
] as const;

/** Whether a settings patch can change a project's actions. */
export function patchTouchesProjectScripts(patch: object | undefined): boolean {
  return (
    patch !== undefined &&
    PROJECT_SCRIPT_SETTING_KEYS.some((key) => Object.prototype.hasOwnProperty.call(patch, key))
  );
}

/**
 * The daemon runs one `project.setup_script` when it creates a worktree. T3 runs every action
 * marked "run on worktree creation", so the daemon's script is those actions' commands in order,
 * or empty when none is marked (which clears it).
 */
export function setupScriptForProject(
  settings: Parameters<typeof resolveProjectScripts>[0],
  project: { readonly id: ProjectId; readonly scripts: readonly ProjectScript[] },
): string {
  return resolveProjectScripts(settings, project)
    .filter((script) => script.runOnWorktreeCreate)
    .map((script) => script.command.trim())
    .filter((command) => command.length > 0)
    .join("\n");
}

export interface SetupScriptSyncProject {
  readonly id: ProjectId;
  readonly scripts: readonly ProjectScript[];
  /** The daemon's current `project.setup_script`. */
  readonly setupScript: string | null | undefined;
}

/** The projects whose daemon setup script differs from the one their actions call for. */
export function projectSetupScriptUpdates(
  settings: Parameters<typeof resolveProjectScripts>[0],
  projects: Iterable<SetupScriptSyncProject>,
): ReadonlyArray<{ readonly projectId: ProjectId; readonly setupScript: string }> {
  const updates: Array<{ projectId: ProjectId; setupScript: string }> = [];
  for (const project of projects) {
    const desired = setupScriptForProject(settings, project);
    if (desired !== (project.setupScript ?? "").trim()) {
      updates.push({ projectId: project.id, setupScript: desired });
    }
  }
  return updates;
}

/**
 * Whether a new worktree thread's first message waits for the setup script: some action that
 * runs on worktree creation has "Wait for it to finish before the agent starts" (`async: false`).
 * The daemon runs those actions as one script, so the wait covers all of them.
 */
export function projectWaitsForSetup(
  settings: Parameters<typeof resolveProjectScripts>[0],
  project: { readonly id: ProjectId; readonly scripts: readonly ProjectScript[] },
): boolean {
  return resolveProjectScripts(settings, project).some(
    (script) => script.runOnWorktreeCreate && script.async === false,
  );
}

/** The actions to run in a thread's folder when it settles. */
export function settleActionsForProject(
  settings: Parameters<typeof resolveProjectScripts>[0],
  project: { readonly id: ProjectId; readonly scripts: readonly ProjectScript[] },
): ReadonlyArray<ProjectScript> {
  return resolveProjectScripts(settings, project).filter(
    (script) => script.runOnSettle === true && script.command.trim().length > 0,
  );
}

/** The terminal a settle action runs in, one per action so a re-settle reuses it. */
export function settleActionTerminalId(scriptId: string): string {
  return `settle-${scriptId}`;
}
