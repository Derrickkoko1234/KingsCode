import type { Thread as DaemonThread } from "@kingscode/protocol";

const DAY_MS = 24 * 60 * 60 * 1000;

/** When the thread last did anything a user would call activity. */
function lastActivityMs(thread: DaemonThread): number {
  return Math.max(
    thread.createdAtMs,
    thread.latestTurnStartedAtMs ?? 0,
    thread.latestTurnFinishedAtMs ?? 0,
  );
}

/**
 * Threads the "Auto-settle inactive threads" setting should settle now. T3's server runs this
 * sweep itself; the KingsCode daemon only applies `auto_settle` (and re-checks that no turn
 * started after the snapshot), so the client decides which threads are due.
 *
 * `daysForProject` returns the project's resolved setting, `null` when auto-settle is off.
 * `shouldKeepThread` exempts threads the user wants left alone, such as ones with an open PR.
 */
export function threadsDueForAutoSettle(
  threads: ReadonlyArray<DaemonThread>,
  daysForProject: (projectId: string) => number | null,
  nowMs: number,
  shouldKeepThread: (thread: DaemonThread) => boolean = () => false,
): DaemonThread[] {
  return threads.filter((thread) => {
    if (thread.archived || shouldKeepThread(thread)) return false;
    // Busy or waiting on the user: never settle out from under them.
    if (thread.status !== "idle" || thread.pendingRequestKind != null) return false;
    const organization = thread.organization;
    if (organization !== undefined && organization !== null) {
      // Already settled, a manual settle/unsettle (`settledOverride`), auto-settle turned off for
      // this thread, pinned, or snoozed: the thread stays where the user put it.
      if (
        organization.settledOverride !== null ||
        organization.settledAtMs !== null ||
        organization.autoSettleDisabledAtMs !== null ||
        organization.pinnedAtMs !== null ||
        (organization.snoozedUntilMs !== null && organization.snoozedUntilMs > nowMs)
      ) {
        return false;
      }
    }
    const days = daysForProject(thread.projectId);
    return days !== null && nowMs - lastActivityMs(thread) >= days * DAY_MS;
  });
}
