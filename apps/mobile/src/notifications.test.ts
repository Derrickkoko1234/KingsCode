import type { Notification } from "@kingscode/protocol";
import assert from "node:assert/strict";
import test from "node:test";

import { countAdditionalUnread, listNotifications } from "./notifications.ts";

function notification(id: string, overrides: Partial<Notification> = {}): Notification {
  return {
    id,
    sourceKind: "bot",
    sourceId: null,
    level: "attention",
    title: "Bot update",
    body: null,
    actions: [{ type: "open_thread", threadId: "thread" }],
    sound: null,
    readAt: null,
    createdAt: "2026-12-11T10:00:00.000Z",
    ...overrides,
  };
}

test("merges newest first and preserves machine-local order and ownership for tied rows", () => {
  const rows = listNotifications([
    {
      id: "desktop",
      label: "Desktop",
      snapshot: { notifications: [notification("same"), notification("second")], unread: 2 },
    },
    {
      id: "server",
      label: "Server",
      snapshot: {
        notifications: [notification("same", { createdAt: "2026-12-11T11:00:00.000Z" })],
        unread: 1,
      },
    },
  ]);
  assert.deepEqual(
    rows.map(({ environmentId, notification }) => [environmentId, notification.id]),
    [
      ["server", "same"],
      ["desktop", "same"],
      ["desktop", "second"],
    ],
  );
});

test("subtracts one direct attention overlap per actionable thread on the same machine", () => {
  const snapshot = {
    unread: 10,
    notifications: [
      notification("overlap"),
      notification("another-update"),
      notification("run-result", { level: "success" }),
      notification("read", { readAt: "2026-12-11T11:00:00.000Z" }),
      notification("read-other-thread", {
        readAt: "2026-12-11T11:00:00.000Z",
        actions: [{ type: "open_thread", threadId: "child" }],
      }),
      notification("separate-item", {
        actions: [
          { type: "open_item", botId: "bot", itemId: "item" },
          { type: "open_thread", threadId: "child" },
        ],
      }),
    ],
  };
  assert.equal(countAdditionalUnread(snapshot, new Set(["thread", "child"])), 9);
  assert.equal(countAdditionalUnread(snapshot, new Set()), 10);
});
