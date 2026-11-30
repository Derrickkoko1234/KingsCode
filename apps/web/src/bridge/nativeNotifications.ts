/**
 * Click routing for native macOS thread notifications.
 *
 * `tauri-plugin-notification` cannot report clicks, so on macOS the Rust shell posts thread
 * notifications through `UNUserNotificationCenter` (`show_thread_notification`) and emits
 * `kingscode://notification-clicked` when one is clicked. This module keeps the live
 * `Notification` stand-ins by tag so a click is delivered as a `click` event on the exact object
 * `ThreadNotificationCoordinator` is listening to (it closes the notification, focuses the window
 * and navigates). A click whose stand-in is gone (page reload, or already forgotten) falls back to
 * navigating straight to the thread when the notification carried its environment id.
 */

export const NOTIFICATION_CLICKED_EVENT = "kingscode://notification-clicked";

/** Closed notifications stay routable briefly: window focus closes them just before a click lands. */
export const CLOSED_NOTIFICATION_GRACE_MS = 10_000;

export interface NotificationClickPayload {
  readonly threadId: string;
  readonly environmentId?: string | null;
  readonly tag?: string | null;
}

export interface NativeNotificationRequest {
  readonly title: string;
  readonly body: string;
  readonly threadId: string;
  readonly environmentId?: string;
  readonly tag?: string;
}

/**
 * The thread a notification belongs to. `ThreadNotificationCoordinator` identifies a notification
 * by its tag alone, so without `options.data` the tag stands in for the thread id: it is echoed
 * back on click and matches the live notification, but cannot be navigated to directly.
 */
export function resolveNotificationRequest(
  title: string,
  options: { body?: string; tag?: string; data?: unknown } | undefined,
): NativeNotificationRequest | null {
  const tag = options?.tag ?? "";
  const rawData: unknown = options?.data;
  const data = isRecord(rawData) ? rawData : null;
  const threadId = nonEmptyString(data?.threadId) ?? (tag.length > 0 ? tag : null);
  if (threadId === null) return null;
  const environmentId = nonEmptyString(data?.environmentId);
  return {
    title,
    body: options?.body ?? "",
    threadId,
    ...(environmentId !== null ? { environmentId } : {}),
    ...(tag.length > 0 ? { tag } : {}),
  };
}

/** Hash route of a thread; the desktop app uses hash history. */
export function threadHash(environmentId: string, threadId: string): string {
  return `#/${encodeURIComponent(environmentId)}/${encodeURIComponent(threadId)}`;
}

export interface NotificationRoute<N> {
  readonly notification: N;
  readonly threadId: string;
  readonly environmentId: string | null;
}

/** Live notification stand-ins by tag. */
export function createNotificationRegistry<N>(options?: {
  readonly graceMs?: number;
  readonly setTimer?: (callback: () => void, ms: number) => unknown;
}) {
  const graceMs = options?.graceMs ?? CLOSED_NOTIFICATION_GRACE_MS;
  const setTimer = options?.setTimer ?? ((callback, ms) => setTimeout(callback, ms));
  const entries = new Map<string, NotificationRoute<N>>();
  return {
    register(tag: string, route: NotificationRoute<N>) {
      if (tag.length > 0) entries.set(tag, route);
    },
    /** Forgets a notification after the grace period unless a newer one took its tag. */
    release(tag: string, notification: N) {
      setTimer(() => {
        if (entries.get(tag)?.notification === notification) entries.delete(tag);
      }, graceMs);
    },
    find(tag: string | null | undefined): NotificationRoute<N> | undefined {
      return tag ? entries.get(tag) : undefined;
    },
    get size() {
      return entries.size;
    },
  };
}

/** Delivers a click to its live notification, else navigates directly when the thread is known. */
export function routeNotificationClick<N>(
  click: NotificationClickPayload,
  registry: ReturnType<typeof createNotificationRegistry<N>>,
  actions: {
    readonly dispatchClick: (notification: N) => void;
    readonly navigate: (hash: string) => void;
  },
): "dispatched" | "navigated" | "ignored" {
  const live = registry.find(click.tag);
  if (live !== undefined) {
    actions.dispatchClick(live.notification);
    return "dispatched";
  }
  const environmentId = nonEmptyString(click.environmentId);
  if (environmentId !== null && click.threadId.length > 0) {
    actions.navigate(threadHash(environmentId, click.threadId));
    return "navigated";
  }
  return "ignored";
}

export function isNotificationClickPayload(value: unknown): value is NotificationClickPayload {
  return isRecord(value) && nonEmptyString(value.threadId) !== null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}
