import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  RuntimeRequestId,
  ThreadId,
  type ServerProvider,
} from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";
import type { OfflineShell } from "./offlineSnapshots.ts";
import { buildAgentsWidgetSnapshot, buildUsageWidgetSnapshot } from "./widgetSnapshots.ts";

test("summarizes threads across paired shells and shows the three newest actionable titles", () => {
  type Thread = OfflineShell["threads"][number];
  function thread(title: string, time: number, fields: Partial<Thread> = {}): Thread {
    const id = ThreadId.make(title);
    return {
      id,
      title,
      projectId: ProjectId.make("project"),
      updatedAt: makeUnsafe(time),
      archivedAt: null,
      deletedAt: null,
      status: "idle",
      pendingRuntimeRequest: null,
      lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
      ...fields,
    };
  }
  const pendingRuntimeRequest = {
    id: RuntimeRequestId.make("request"),
    kind: "permission",
    createdAt: makeUnsafe(0),
  } as const;
  assert.deepEqual(
    buildAgentsWidgetSnapshot([
      {
        threads: [
          thread("Oldest", 1, { pendingRuntimeRequest }),
          thread("Newer", 3, { status: "running", pendingRuntimeRequest }),
          thread("Running", 5, { status: "completed", activityRunStatus: "running" }),
        ],
      },
      undefined,
      {
        threads: [
          thread("Newest", 4, { lastErrorClass: "usage_limit" }),
          thread("Older", 2, { pendingRuntimeRequest }),
          thread("Archived", 6, { pendingRuntimeRequest, archivedAt: makeUnsafe(6) }),
          thread("Deleted", 7, { status: "running", deletedAt: makeUnsafe(7) }),
        ],
      },
    ]),
    { running: 1, needsAction: 4, titles: ["Newest", "Newer", "Older"] },
  );
  assert.deepEqual(buildAgentsWidgetSnapshot([]), { running: 0, needsAction: 0, titles: [] });
});

test("shows each provider's tightest window using the freshest report for a shared login", () => {
  const now = Date.parse("2026-12-11T12:00:00Z");
  function provider(driver: string, usedPercent: number, checkedAt: string): ServerProvider {
    return {
      instanceId: ProviderInstanceId.make(driver),
      driver: ProviderDriverKind.make(driver),
      enabled: true,
      installed: true,
      version: null,
      status: "ready",
      auth: { status: "authenticated", email: "agent@example.test" },
      checkedAt,
      models: [],
      slashCommands: [],
      skills: [],
      usageLimits: {
        checkedAt,
        windows: [
          { id: "session", kind: "session", label: "5-hour", usedPercent: 10 },
          { id: "week", kind: "weekly", label: "Weekly", usedPercent },
        ],
      },
    };
  }
  const old = "2026-12-11T10:00:00Z";
  const fresh = "2026-12-11T11:00:00Z";
  const snapshot = buildUsageWidgetSnapshot(
    [
      { id: "laptop", label: "Laptop", config: { providers: [provider("codex", 95, old)] } },
      {
        id: "desktop",
        label: "Desktop",
        config: {
          providers: [provider("codex", 45, fresh), provider("claudeAgent", 70, fresh)],
        },
      },
      { id: "offline", label: "Offline", config: null },
    ],
    now,
  );
  assert.deepEqual(
    snapshot.limits.map(({ driver, window, remaining }) => ({ driver, window, remaining })),
    [
      { driver: "claudeAgent", window: "Weekly", remaining: 30 },
      { driver: "codex", window: "Weekly", remaining: 55 },
    ],
  );
  assert.deepEqual(buildUsageWidgetSnapshot([], now), { limits: [] });
});
