// Mobile's automation session and the display rules that depend on daemon data.
import { formatFutureScheduledRun } from "@t3tools/client-runtime/scheduled-task-presentation";
import {
  scheduledTaskThreadMode,
  type ScheduledTask,
  type ScheduledTaskListResult,
  type ScheduledTaskMutationResult,
  type ScheduledTaskRunNowInput,
  type ScheduledTaskRunNowResult,
  type ScheduledTaskSetEnabledInput,
  type WorkflowRunDetail,
  type WorkflowRunsSnapshot,
} from "@t3tools/contracts";

/** Automation RPCs scoped to the existing connection to one paired machine. */
export interface AutomationSession {
  readonly subscribeScheduledTasks: (
    onSnapshot: (snapshot: ScheduledTaskListResult) => void,
    onEnd: (error?: unknown) => void,
  ) => () => void;
  readonly subscribeWorkflows: (
    onSnapshot: (snapshot: WorkflowRunsSnapshot) => void,
    onEnd: (error?: unknown) => void,
  ) => () => void;
  readonly setScheduledTaskEnabled: (
    input: ScheduledTaskSetEnabledInput,
  ) => Promise<ScheduledTaskMutationResult>;
  readonly runScheduledTaskNow: (
    input: ScheduledTaskRunNowInput,
  ) => Promise<ScheduledTaskRunNowResult>;
  readonly getWorkflowRun: (runId: string, signal: AbortSignal) => Promise<WorkflowRunDetail>;
}

/** Uses the daemon's next occurrence and distinguishes paused and on-demand schedules. */
export function describeNextScheduledRun(
  task: Pick<ScheduledTask, "blockedByPolicy" | "enabled" | "schedule" | "nextRunAt">,
  nowMs: number,
): string {
  if (task.blockedByPolicy !== undefined) return task.blockedByPolicy;
  if (!task.enabled) return "Schedule paused";
  if (task.schedule.type === "webhook") return "Listening for requests";
  if (task.nextRunAt === null) return "No upcoming run";

  const remainingMs = Date.parse(task.nextRunAt) - nowMs;
  if (!Number.isFinite(remainingMs)) return "No upcoming run";
  if (remainingMs <= 0) return "Next run due";
  return `Next run ${formatFutureScheduledRun(remainingMs)}`;
}

/** Web offers manual runs for clock schedules, including paused tasks. */
export function canRunScheduledTaskNow(
  task: Pick<ScheduledTask, "schedule" | "lastRunStatus" | "blockedByPolicy">,
): boolean {
  return (
    task.schedule.type !== "webhook" &&
    task.lastRunStatus !== "running" &&
    task.blockedByPolicy === undefined
  );
}

/** Only a bound task identifies a thread reliably, as in web's scheduled-task settings. */
export function getScheduledTaskThread(task: Pick<ScheduledTask, "threadId" | "threadMode">) {
  return scheduledTaskThreadMode(task) === "new_thread" ? null : task.threadId;
}
