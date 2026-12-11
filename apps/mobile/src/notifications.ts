import type {
  Notification,
  NotificationActResult,
  NotificationListResult,
} from "@kingscode/protocol";

/** Inbox operations on one machine's current connection. Empty ids mark every entry read. */
export interface NotificationSession {
  readonly subscribe: (
    onSnapshot: (snapshot: NotificationListResult) => void,
    onEnd: () => void,
  ) => () => void;
  readonly markRead: (ids: readonly string[]) => Promise<void>;
  readonly act: (id: string, actionIndex: number) => Promise<NotificationActResult>;
}

/** A notification paired with the machine that owns its ids and actions. */
export interface NotificationRowData {
  readonly environmentId: string;
  readonly environmentLabel: string;
  readonly notification: Notification;
}

/** Merges the daemon's newest-first snapshots while preserving each machine's tie order. */
export function listNotifications(
  machines: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly snapshot?: NotificationListResult | undefined;
  }>,
): NotificationRowData[] {
  return machines
    .flatMap(({ id, label, snapshot }) =>
      (snapshot?.notifications ?? []).map((notification) => ({
        environmentId: id,
        environmentLabel: label,
        notification,
      })),
    )
    .sort(
      (left, right) =>
        Date.parse(right.notification.createdAt) - Date.parse(left.notification.createdAt),
    );
}

/** Adds only unread entries beyond the threads already represented in Needs Action. */
export function countAdditionalUnread(
  snapshot: NotificationListResult,
  needsActionThreadIds: ReadonlySet<string>,
): number {
  // Only attention entries primarily opening a Needs Action thread can duplicate its badge.
  // An item with a secondary chat link is its own task. Count at most one overlap per thread.
  const overlap = new Set<string>();
  for (const notification of snapshot.notifications) {
    const action = notification.actions[0];
    if (
      notification.readAt === null &&
      notification.level === "attention" &&
      action?.type === "open_thread" &&
      needsActionThreadIds.has(action.threadId)
    ) {
      overlap.add(action.threadId);
    }
  }
  // The daemon counts unread entries beyond the newest 100 it sends.
  return Math.max(0, snapshot.unread - overlap.size);
}
