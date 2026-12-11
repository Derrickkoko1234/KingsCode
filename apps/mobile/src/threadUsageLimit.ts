import {
  limitRecoveryOwnsSnooze,
  limitRecoveryScheduleState,
  toggleLimitRecovery,
} from "@t3tools/client-runtime/state/thread-execution";
import type {
  CommandId,
  OrchestrationV2Command,
  OrchestrationV2ThreadShell,
} from "@t3tools/contracts";
import { formatDuration } from "@t3tools/shared/usageLimitsCopy";
import * as DateTime from "effect/DateTime";

type LimitThread = Pick<
  OrchestrationV2ThreadShell,
  | "id"
  | "status"
  | "activityRunStatus"
  | "activeRunId"
  | "lastErrorClass"
  | "latestRunId"
  | "latestRunCompletedAt"
  | "updatedAt"
  | "usageLimitResetAt"
  | "settledOverride"
  | "pendingRuntimeRequest"
  | "limitRecovery"
  | "snoozedUntil"
>;

/** A current limit pause, including pauses for which the provider gave no reset time. */
export function isThreadUsageLimited(thread: LimitThread) {
  return (
    thread.status === "failed" &&
    thread.lastErrorClass === "usage_limit" &&
    thread.activityRunStatus == null &&
    thread.activeRunId === null
  );
}

/** Formats a reset or scheduled resume relative to the phone's clock. */
export function threadLimitCountdown(at: string | null, now: number, resumes = false) {
  const time = at === null ? NaN : Date.parse(at);
  if (!Number.isFinite(time)) return "Reset time unavailable. Retry manually.";
  const remaining = time - now;
  if (remaining <= 0) {
    return now - time < 60_000 ? "Reset just now" : `Reset ${formatDuration(now - time)} ago`;
  }
  const delay = remaining < 60_000 ? "in less than 1m" : `in ${formatDuration(remaining)}`;
  return `${resumes ? "Resumes" : "Resets"} ${delay}`;
}

/** Adapts the live shell's timestamps and request state to the shared web recovery rules. */
export function threadLimitState(thread: LimitThread, now: number, requestPending: boolean) {
  if (!isThreadUsageLimited(thread)) return null;
  const runId = thread.latestRunId;
  const resetAt = thread.usageLimitResetAt ?? null;
  const resetPassed = resetAt !== null && Date.parse(resetAt) <= now;
  const snoozedUntil = thread.snoozedUntil ? DateTime.formatIso(thread.snoozedUntil) : null;
  const recovery = thread.limitRecovery ?? null;
  const { canSchedule, resumes, displayAt } =
    runId === null
      ? { canSchedule: false, resumes: false, displayAt: resetAt }
      : limitRecoveryScheduleState({
          runId,
          resetAt,
          stoppedAt: DateTime.formatIso(thread.latestRunCompletedAt ?? thread.updatedAt),
          settled: thread.settledOverride === "settled",
          requestPending: requestPending || thread.pendingRuntimeRequest !== null,
          recovery,
          snoozedUntil,
        });
  const snoozed =
    !resetPassed && limitRecoveryOwnsSnooze({ runId, resetAt, recovery, snoozedUntil });
  const resumesUpcoming = resumes && displayAt !== null && Date.parse(displayAt) > now;
  return {
    canSchedule,
    resumes,
    snoozed,
    resetPassed,
    countdown: threadLimitCountdown(resumesUpcoming ? displayAt : resetAt, now, resumesUpcoming),
  };
}

/** Targets the exact limited run and the observed reset, so stale actions cannot affect later runs. */
export function buildLimitRecoveryCommand(
  thread: LimitThread,
  commandId: CommandId,
  action: "resume" | "snooze",
  now: number,
  requestPending: boolean,
): Extract<OrchestrationV2Command, { type: "thread.metadata.update" }> | null {
  const state = threadLimitState(thread, now, requestPending);
  const runId = thread.latestRunId;
  const resetAt = thread.usageLimitResetAt;
  if (
    !state?.canSchedule ||
    runId === null ||
    resetAt == null ||
    (action === "snooze" && state.resetPassed)
  ) {
    return null;
  }
  return {
    type: "thread.metadata.update",
    commandId,
    threadId: thread.id,
    limitRecovery: toggleLimitRecovery(
      runId,
      resetAt,
      action,
      action === "resume" ? state.resumes : state.snoozed,
    ),
  };
}
