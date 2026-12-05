/**
 * The sidebar's notifications inbox: a bell with the unread count that opens the newest
 * notifications from the daemon's inbox, each row following its first action.
 */
import type { Notification, NotificationAction } from "@kingscode/protocol";
import { BellIcon } from "lucide-react";
import { useGT } from "gt-react";
import { useState } from "react";

import { formatRelativeTime } from "../../timestampFormat";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";
import { NotificationLevelIcon } from "./notificationPresentation";
import { useNotifications } from "./useNotifications";

function actionLabel(gt: ReturnType<typeof useGT>, action: NotificationAction): string {
  switch (action.type) {
    case "open_thread":
      return gt("Open thread");
    case "open_url":
      return gt("Open link");
    case "open_bot":
      return gt("Open bot");
    case "open_item":
      return gt("Open item");
  }
}

function NotificationRow({
  notification,
  onOpen,
  onAction,
}: {
  notification: Notification;
  onOpen: () => void;
  onAction: (actionIndex: number) => void;
}) {
  const gt = useGT();
  const relative = formatRelativeTime(notification.createdAt);
  return (
    <li className="rounded-md transition-colors hover:bg-sidebar-row-hover">
      <button
        type="button"
        className="flex w-full items-start gap-2 px-2 py-1.5 text-left"
        onClick={onOpen}
      >
        <NotificationLevelIcon level={notification.level} className="mt-0.5" />
        <span className="min-w-0 flex-1">
          <span className="flex items-baseline gap-1.5">
            <span className="min-w-0 flex-1 truncate text-xs font-medium">
              {notification.title}
            </span>
            {notification.readAt === null ? (
              <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-info" />
            ) : null}
            {relative !== null ? (
              <span className="shrink-0 text-2xs text-muted-foreground">{relative.label}</span>
            ) : null}
          </span>
          {notification.body !== null ? (
            <span className="mt-0.5 line-clamp-2 block text-xs text-muted-foreground">
              {notification.body}
            </span>
          ) : null}
        </span>
      </button>
      {notification.actions.length > 1 ? (
        <div className="flex flex-wrap gap-1 px-2 pb-1.5">
          {notification.actions.slice(1).map((action, index) => (
            <button
              key={index}
              type="button"
              className="rounded-sm px-1.5 py-0.5 text-2xs text-muted-foreground underline-offset-2 hover:underline"
              onClick={() => onAction(index + 1)}
            >
              {actionLabel(gt, action)}
            </button>
          ))}
        </div>
      ) : null}
    </li>
  );
}

export function NotificationsInbox() {
  const gt = useGT();
  const { notifications, unread, markRead, act } = useNotifications();
  const [open, setOpen] = useState(false);
  return (
    <SidebarMenuItem className="shrink-0">
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger
          render={
            <SidebarMenuButton aria-label={gt("Notifications")} className="relative" size="icon" />
          }
        >
          <BellIcon />
          {unread > 0 ? (
            <span className="pointer-events-none absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-2xs font-medium text-primary-foreground tabular-nums">
              {unread > 99 ? "99+" : unread}
            </span>
          ) : null}
        </PopoverTrigger>
        <PopoverPopup side="top" align="start" padding="compact" width="md">
          <div className="flex items-center justify-between gap-2 px-2 py-1">
            <span className="text-xs font-medium">{gt("Notifications")}</span>
            <button
              type="button"
              className="text-2xs text-muted-foreground underline-offset-2 hover:underline"
              onClick={() => markRead([])}
            >
              {gt("Mark all read")}
            </button>
          </div>
          {notifications.length === 0 ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">{gt("No notifications yet.")}</p>
          ) : (
            <ul className="flex max-h-96 flex-col gap-0.5 overflow-y-auto">
              {notifications.map((notification) => (
                <NotificationRow
                  key={notification.id}
                  notification={notification}
                  onOpen={() => {
                    act(notification, 0);
                    setOpen(false);
                  }}
                  onAction={(actionIndex) => {
                    act(notification, actionIndex);
                    setOpen(false);
                  }}
                />
              ))}
            </ul>
          )}
        </PopoverPopup>
      </Popover>
    </SidebarMenuItem>
  );
}
