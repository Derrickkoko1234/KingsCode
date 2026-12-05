/**
 * Presents the daemon's new inbox notifications while the app is open: a desktop notification
 * when the window is in the background, a toast when it is in front, and the sending bot's
 * sound when it has one. No UI of its own.
 */
import type { NotificationLevel } from "@kingscode/protocol";
import { useGT } from "gt-react";
import { useEffect, useRef } from "react";

import { getClientSettings } from "../../hooks/useSettings";
import { hasDesktopNotifications } from "../../threadNotifications";
import { playBotTone } from "../bots/botSounds";
import { toastManager } from "../ui/toast";
import { NotificationLevelIcon } from "./notificationPresentation";
import { useNotifications } from "./useNotifications";

const TOAST_TYPE: Readonly<Record<NotificationLevel, "info" | "success" | "warning" | "error">> = {
  info: "info",
  success: "success",
  attention: "warning",
  error: "error",
};

export function NotificationNativeCoordinator() {
  const gt = useGT();
  const { notifications, loaded, act } = useNotifications();
  const seenIds = useRef<Set<string> | null>(null);

  useEffect(() => {
    if (!loaded) return;
    // The first snapshot is the inbox as it already stood; only notifications after it are new.
    const seen = seenIds.current;
    if (seen === null) {
      seenIds.current = new Set(notifications.map((notification) => notification.id));
      return;
    }
    const { notificationMode: mode, inAppNotificationsEnabled } = getClientSettings();
    const focused = document.visibilityState === "visible" && document.hasFocus();
    for (const notification of notifications) {
      if (seen.has(notification.id)) continue;
      seen.add(notification.id);
      if (notification.readAt !== null) continue;
      // The bot's own sound setting decides this, whatever the app's notification mode is;
      // notifications arriving together play once.
      if (notification.sound !== null) playBotTone(notification.sound);
      if (focused && inAppNotificationsEnabled) {
        const toastId = toastManager.add({
          type: TOAST_TYPE[notification.level],
          title: notification.title,
          description: notification.body ?? undefined,
          data: {
            hideCopyButton: true,
            leadingIcon: <NotificationLevelIcon level={notification.level} className="size-4" />,
          },
          actionProps: {
            children: gt("Open"),
            onClick: () => {
              toastManager.close(toastId);
              act(notification, 0);
            },
          },
        });
        continue;
      }
      if (
        !hasDesktopNotifications(mode) ||
        focused ||
        typeof Notification === "undefined" ||
        Notification.permission !== "granted"
      )
        continue;
      try {
        const desktopNotification = new Notification(notification.title, {
          body: notification.body ?? "",
          silent: true,
        });
        desktopNotification.addEventListener("click", () => {
          desktopNotification.close();
          window.focus();
          void window.desktopBridge?.revealWindow().catch(() => undefined);
          act(notification, 0);
        });
      } catch {
        // Some browsers expose Notification but reject desktop presentation.
      }
    }
  }, [loaded, notifications, act, gt]);

  return null;
}
