import type { OrchestrationV2ShellSnapshot, OrchestrationV2ThreadShell } from "@t3tools/contracts";

type ThreadActivity = Pick<
  OrchestrationV2ThreadShell,
  "status" | "activityRunStatus" | "pendingRuntimeRequest" | "lastErrorClass"
>;
type ThreadSummary = ThreadActivity &
  Pick<
    OrchestrationV2ThreadShell,
    "id" | "title" | "projectId" | "archivedAt" | "deletedAt" | "updatedAt"
  >;
type ShellRows = {
  readonly projects: ReadonlyArray<
    Pick<OrchestrationV2ShellSnapshot["projects"][number], "id" | "title">
  >;
  readonly threads: readonly ThreadSummary[];
};

type InboxSection = "Needs Action" | "Active Now" | "Recent";

export interface ThreadRowData {
  readonly id: string;
  readonly title: string;
  readonly projectTitle: string;
  readonly environmentId: string;
  readonly environmentLabel: string;
  readonly updatedAtMs: number;
  readonly activity: ThreadActivity;
}

const statusLabels = {
  idle: "Idle",
  queued: "Queued",
  preparing: "Preparing",
  starting: "Starting",
  running: "Running",
  waiting: "Waiting",
  completed: "Completed",
  interrupted: "Interrupted",
  failed: "Failed",
  cancelled: "Cancelled",
  rolled_back: "Rolled back",
} satisfies Record<OrchestrationV2ThreadShell["status"], string>;

/** Uses the shell's pending request and run status to place a thread and label it. */
export function getThreadStatus(thread: ThreadActivity): { section: InboxSection; label: string } {
  const request = thread.pendingRuntimeRequest;
  // The KingsCode shell groups secret cards under user input.
  if (request?.kind === "user_input" || request?.kind === "mcp-elicitation" || request?.userOnly) {
    return { section: "Needs Action", label: "Input needed" };
  }
  if (request) return { section: "Needs Action", label: "Approval needed" };
  if (thread.lastErrorClass === "usage_limit")
    return { section: "Needs Action", label: "Usage limit" };

  const status = thread.activityRunStatus ?? thread.status;
  const isActive = status === "running" || status === "starting" || status === "preparing";
  return { section: isActive ? "Active Now" : "Recent", label: statusLabels[status] };
}

function compareNewest(left: ThreadRowData, right: ThreadRowData) {
  return right.updatedAtMs - left.updatedAtMs;
}

/** Builds browsable rows from one shell, optionally limited to a single project. */
export function listEnvironmentThreads(
  environment: { readonly id: string; readonly label: string },
  shell?: ShellRows,
  projectId?: string,
): ThreadRowData[] {
  if (!shell) return [];
  const projectTitles = new Map(shell.projects.map((project) => [project.id, project.title]));
  return shell.threads
    .filter(
      (thread) =>
        thread.archivedAt === null &&
        thread.deletedAt === null &&
        (projectId === undefined || thread.projectId === projectId),
    )
    .map((thread) => ({
      id: thread.id,
      title: thread.title,
      projectTitle: projectTitles.get(thread.projectId) ?? "Unknown project",
      environmentId: environment.id,
      environmentLabel: environment.label,
      updatedAtMs: thread.updatedAt.epochMilliseconds,
      activity: thread,
    }))
    .sort(compareNewest);
}

/** Groups merged rows by urgency, with the newest rows first within each visible section. */
export function groupInboxThreads(threads: readonly ThreadRowData[]) {
  const groups: Record<InboxSection, ThreadRowData[]> = {
    "Needs Action": [],
    "Active Now": [],
    Recent: [],
  };
  for (const thread of threads) groups[getThreadStatus(thread.activity).section].push(thread);
  return Object.entries(groups)
    .filter(([, data]) => data.length > 0)
    .map(([title, data]) => ({ title, data: data.sort(compareNewest) }));
}
