/**
 * The daemon's notification inbox: one snapshot from `notifications.subscribe`, then the same
 * snapshot pushed on the `"notifications"` topic, with `markRead` and `act` sent back.
 */
import type {
  Notification,
  NotificationActResult,
  NotificationListResult,
  NotificationMarkReadResult,
} from "@kingscode/protocol";
import { useNavigate } from "@tanstack/react-router";
import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import { ThreadId } from "@t3tools/contracts";
import { useCallback, useEffect, useState } from "react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../../client/webDaemonClient";
import { KINGSCODE_SUPPORTS } from "../../kingsCodeFeatures";
import { usePrimaryEnvironmentId } from "../../state/environments";
import { buildThreadRouteParams } from "../../threadRoutes";

export interface NotificationsState {
  readonly notifications: ReadonlyArray<Notification>;
  readonly unread: number;
  /** Whether the daemon's first snapshot has arrived, so later notifications are known new. */
  readonly loaded: boolean;
  /** Mark the given notifications read; an empty list marks every one read. */
  readonly markRead: (ids: ReadonlyArray<string>) => void;
  /** Run the notification's action at `actionIndex` and follow where it points. */
  readonly act: (notification: Notification, actionIndex: number) => void;
}

/** Why: a notification's `open_url` action must not hand the browser a `javascript:` URL. */
function httpUrlOrNull(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

export function useNotifications(): NotificationsState {
  const navigate = useNavigate();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const daemonActive = isKingsCodeDaemonActive();
  const [notifications, setNotifications] = useState<ReadonlyArray<Notification>>([]);
  const [unread, setUnread] = useState(0);
  const [loaded, setLoaded] = useState(false);

  const applySnapshot = useCallback((raw: unknown) => {
    const snapshot = raw as NotificationListResult;
    setNotifications(snapshot.notifications);
    setUnread(snapshot.unread);
    setLoaded(true);
  }, []);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- daemon topic subscription: the snapshot, then live changes
  useEffect(() => {
    if (!KINGSCODE_SUPPORTS.bots || !daemonActive) {
      setNotifications([]);
      setUnread(0);
      setLoaded(false);
      return;
    }
    const client = getKingsCodeDaemonClient();
    let active = true;
    const load = () => {
      client
        .request<NotificationListResult>("notifications.subscribe", {})
        .then((snapshot) => {
          if (active) applySnapshot(snapshot);
        })
        .catch(() => undefined);
    };
    const unlisten = client.subscribeTopic("notifications", (payload) => {
      if (active) applySnapshot(payload);
    });
    load();
    // A dropped socket misses changes; ask again after it reconnects.
    let dropped = false;
    const unlistenConnection =
      typeof client.onConnectionStateChange === "function"
        ? client.onConnectionStateChange((state) => {
            if (state !== "connected") {
              dropped = true;
              return;
            }
            if (!dropped) return;
            dropped = false;
            load();
          })
        : () => undefined;
    return () => {
      active = false;
      unlisten();
      unlistenConnection();
    };
  }, [daemonActive, applySnapshot]);

  const markRead = useCallback(
    (ids: ReadonlyArray<string>) => {
      if (!KINGSCODE_SUPPORTS.bots || !daemonActive) return;
      getKingsCodeDaemonClient()
        .request<NotificationMarkReadResult>("notifications.markRead", { ids: [...ids] })
        .then((result) => setUnread(result.unread))
        .catch(() => undefined);
    },
    [daemonActive],
  );

  const act = useCallback(
    (notification: Notification, actionIndex: number) => {
      if (!KINGSCODE_SUPPORTS.bots || !daemonActive) return;
      getKingsCodeDaemonClient()
        .request<NotificationActResult>("notifications.act", {
          id: notification.id,
          actionIndex,
        })
        .then((result) => {
          const action = result.action;
          if (action === null) return;
          if (action.type === "open_thread") {
            if (primaryEnvironmentId === null) return;
            const ref = scopeThreadRef(primaryEnvironmentId, ThreadId.make(action.threadId));
            void navigate({
              to: "/$environmentId/$threadId",
              params: buildThreadRouteParams(ref),
            });
            return;
          }
          if (action.type === "open_url") {
            const url = httpUrlOrNull(action.url);
            if (url !== null) window.open(url, "_blank", "noopener,noreferrer");
            return;
          }
          if (!KINGSCODE_SUPPORTS.bots) return;
          if (action.type === "open_item") {
            void navigate({
              to: "/bots",
              search: { bot: action.botId, tab: "overview", item: action.itemId },
            });
            return;
          }
          // An `open_bot` action opens that bot's page.
          void navigate({ to: "/bots", search: { bot: action.botId } });
        })
        .catch(() => undefined);
    },
    [daemonActive, navigate, primaryEnvironmentId],
  );

  return { notifications, unread, loaded, markRead, act };
}
