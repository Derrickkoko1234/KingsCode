import type { Thread as DaemonThread, ThreadOrganization } from "@kingscode/protocol";
import { describe, expect, it } from "vite-plus/test";

import { threadsDueForAutoSettle } from "./kingsCodeAutoSettle.ts";

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.parse("2026-11-30T12:00:00.000Z");

const ORGANIZATION: ThreadOrganization = {
  pinnedAtMs: null,
  pinOrderKey: null,
  activeOrderKey: null,
  settledOverride: null,
  settledAtMs: null,
  unsettledAtMs: null,
  snoozedUntilMs: null,
  snoozedAtMs: null,
  autoSettleDisabledAtMs: null,
};

function thread(id: string, overrides: Partial<DaemonThread> = {}): DaemonThread {
  return {
    id,
    projectId: "project-a",
    title: id,
    provider: "claude",
    providerAgentId: "claude",
    model: null,
    providerSessionId: null,
    workspaceMode: "local",
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    baseRef: null,
    worktreePath: null,
    status: "idle",
    archived: false,
    lastSeq: 0,
    createdAtMs: NOW - 30 * DAY,
    updatedAtMs: NOW - 30 * DAY,
    latestTurnId: "turn-1",
    latestTurnStatus: "completed",
    latestTurnStartedAtMs: NOW - 10 * DAY,
    latestTurnFinishedAtMs: NOW - 10 * DAY,
    ...overrides,
  } as DaemonThread;
}

const sevenDays = () => 7;

describe("threadsDueForAutoSettle", () => {
  it("settles idle threads past the threshold and keeps recent ones", () => {
    const due = threadsDueForAutoSettle(
      [
        thread("old"),
        thread("wire-nulls", { pendingRequestKind: null, organization: null }),
        thread("recent", { latestTurnFinishedAtMs: NOW - 2 * DAY }),
        thread("new-empty", {
          createdAtMs: NOW - DAY,
          latestTurnId: null,
          latestTurnStartedAtMs: null,
          latestTurnFinishedAtMs: null,
        }),
      ],
      sevenDays,
      NOW,
    );
    expect(due.map((t) => t.id)).toEqual(["old", "wire-nulls"]);
  });

  it("skips busy, archived, and user-filed threads", () => {
    const due = threadsDueForAutoSettle(
      [
        thread("running", { status: "running" }),
        thread("waiting", { pendingRequestKind: "permission" }),
        thread("archived", { archived: true }),
        thread("pinned", { organization: { ...ORGANIZATION, pinnedAtMs: NOW - 20 * DAY } }),
        thread("settled", { organization: { ...ORGANIZATION, settledAtMs: NOW - 5 * DAY } }),
        thread("kept-active", { organization: { ...ORGANIZATION, settledOverride: "active" } }),
        thread("opted-out", {
          organization: { ...ORGANIZATION, autoSettleDisabledAtMs: NOW - 20 * DAY },
        }),
        thread("snoozed", { organization: { ...ORGANIZATION, snoozedUntilMs: NOW + DAY } }),
        thread("snooze-over", { organization: { ...ORGANIZATION, snoozedUntilMs: NOW - DAY } }),
      ],
      sevenDays,
      NOW,
    );
    expect(due.map((t) => t.id)).toEqual(["snooze-over"]);
  });

  it("uses each project's setting and skips projects with it off", () => {
    const due = threadsDueForAutoSettle(
      [thread("a"), thread("b", { projectId: "project-b" })],
      (projectId) => (projectId === "project-a" ? null : 7),
      NOW,
    );
    expect(due.map((t) => t.id)).toEqual(["b"]);
  });

  it("skips threads the caller keeps", () => {
    const due = threadsDueForAutoSettle(
      [thread("with-open-pr"), thread("plain")],
      sevenDays,
      NOW,
      (candidate) => candidate.id === "with-open-pr",
    );
    expect(due.map((t) => t.id)).toEqual(["plain"]);
  });
});
