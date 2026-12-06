import type { EnvironmentId, ProjectId } from "@t3tools/contracts";
import { useGT } from "gt-react";
import { useRef } from "react";

import { agentSessionImport } from "../../state/agentSessions";
import { useAtomCommand } from "../../state/use-atom-command";
import { toastManager } from "../ui/toast";

interface ImportTarget {
  readonly environmentId: EnvironmentId;
  readonly id: ProjectId;
  readonly workspaceRoot: string;
}

/**
 * Imports the Claude Code and Codex CLI sessions recorded in a project's folder as threads, so
 * work started in a terminal continues in KingsCode.
 */
export function useImportCliSessions() {
  const gt = useGT();
  const importSessions = useAtomCommand(agentSessionImport, {
    label: gt("Import CLI sessions"),
  });
  const inFlight = useRef(new Set<string>());

  return async (project: ImportTarget) => {
    const key = `${project.environmentId}:${project.id}`;
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    // Atom commands report failures in their result rather than throwing, so the key is always
    // released here (React Compiler cannot compile `try`/`finally`).
    const result = await importSessions({
      environmentId: project.environmentId,
      input: { projectId: project.id, expectedWorkspaceRoot: project.workspaceRoot },
    });
    inFlight.current.delete(key);
    if (result._tag !== "Success") return;
    const { importedCount, skippedCount } = result.value;
    toastManager.add({
      type: importedCount > 0 ? "success" : "info",
      title:
        importedCount > 0
          ? gt("Imported {count, plural, one {{count} session} other {{count} sessions}}", {
              count: importedCount,
            })
          : gt("No new CLI sessions"),
      description:
        skippedCount > 0
          ? gt(
              "{count, plural, one {{count} session} other {{count} sessions}} could not be imported (no matching agent is enabled, or the transcript was empty).",
              { count: skippedCount },
            )
          : importedCount > 0
            ? gt("They appear in the sidebar and continue the same CLI conversation.")
            : gt(
                "Claude Code and Codex sessions started in this folder outside KingsCode show up here.",
              ),
    });
  };
}
