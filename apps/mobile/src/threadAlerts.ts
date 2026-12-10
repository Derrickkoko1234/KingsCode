// Detects alert-worthy changes between consecutive live shells from one machine.
import type { OrchestrationV2ThreadShell } from "@t3tools/contracts";

import { getThreadRunStatus, getThreadStatus, isLiveThread, type ThreadRowData } from "./inbox.ts";
import type { ConnectionStatus } from "./reconnect.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";

type AlertThread = ThreadRowData["activity"] &
  Pick<OrchestrationV2ThreadShell, "id" | "title" | "archivedAt" | "deletedAt">;

type AlertConnection = {
  readonly status: ConnectionStatus;
  readonly shell?: { readonly threads: readonly AlertThread[] };
};

export interface ThreadAlert {
  readonly environmentId: string;
  readonly environmentLabel: string;
  readonly threadId: string;
  readonly title: string;
  readonly reason: string;
  readonly needsAction: boolean;
}

const runFinishReasons = {
  completed: "Run completed",
  failed: "Run failed",
  interrupted: "Run interrupted",
} as const;

/** Reports each eligible change after the first connected snapshot establishes a baseline. */
export function getThreadAlerts(
  environment: Pick<SavedEnvironment, "id" | "label">,
  previous: AlertConnection | undefined,
  current: AlertConnection,
  viewedThreadId?: string,
): ThreadAlert[] {
  // A watcher can keep its old shell for browsing after the connection drops.
  if (previous?.status !== "connected" || current.status !== "connected") return [];
  const previousThreads = previous.shell?.threads;
  const currentThreads = current.shell?.threads;
  if (!previousThreads || !currentThreads || previousThreads === currentThreads) return [];

  const previousById = new Map(
    previousThreads.filter(isLiveThread).map((thread) => [thread.id, thread]),
  );
  const alerts: ThreadAlert[] = [];
  for (const thread of currentThreads) {
    if (thread.id === viewedThreadId || !isLiveThread(thread)) continue;

    const previousThread = previousById.get(thread.id);
    const status = getThreadStatus(thread);
    const needsAction =
      status.section === "Needs Action" &&
      (!previousThread || getThreadStatus(previousThread).section !== "Needs Action");
    const runStatus = getThreadRunStatus(thread);
    const finished =
      previousThread &&
      getThreadRunStatus(previousThread) === "running" &&
      (runStatus === "completed" || runStatus === "failed" || runStatus === "interrupted");
    if (!needsAction && !finished) continue;

    const reasons = [];
    if (needsAction) reasons.push(status.label);
    if (finished) reasons.push(runFinishReasons[runStatus]);
    alerts.push({
      environmentId: environment.id,
      environmentLabel: environment.label,
      threadId: thread.id,
      title: thread.title,
      reason: reasons.join(" · "),
      needsAction,
    });
  }
  return alerts;
}
