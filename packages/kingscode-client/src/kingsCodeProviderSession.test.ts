import { describe, expect, it } from "vite-plus/test";
import type { Thread } from "@kingscode/protocol";
import {
  canDetachThreadProviderSession,
  canForkProjectedAssistantItem,
  threadCanSteer,
  threadSupportsProviderHandoff,
} from "@t3tools/client-runtime/state/thread-workflows";
import { buildThreadProjection, KINGSCODE_SESSION_CAPABILITIES } from "./kingsCodeAdapter.ts";

const baseThread: Thread = {
  id: "thread-s",
  projectId: "proj-1",
  title: "Session",
  provider: "acp",
  providerAgentId: "opencode",
  model: null,
  providerSessionId: "sess-1",
  workspaceMode: "local",
  runtimeMode: "approval-required",
  interactionMode: "default",
  branch: null,
  baseRef: null,
  worktreePath: null,
  status: "idle",
  archived: false,
  lastSeq: 0,
  createdAtMs: 1_700_000_000_000,
  updatedAtMs: 1_700_000_001_000,
  latestTurnId: null,
  latestTurnStatus: null,
  latestTurnStartedAtMs: null,
  latestTurnFinishedAtMs: null,
  sideChat: false,
};

describe("KingsCode provider sessions", () => {
  it("projects the thread's agent session so it can be detached (Restart agent session)", () => {
    const projection = buildThreadProjection({
      thread: baseThread,
      turns: [],
      events: [],
      projectRootPath: "/repo",
    });
    expect(projection.providerSessions).toHaveLength(1);
    const [session] = projection.providerSessions;
    expect(session?.id).toBe("sess-1");
    expect(session?.cwd).toBe("/repo");
    expect(session?.status).toBe("ready");
    expect(canDetachThreadProviderSession(projection)).toBe(true);
  });

  it("projects no session before the agent has started one", () => {
    const projection = buildThreadProjection({
      thread: { ...baseThread, providerSessionId: null },
      turns: [],
      events: [],
    });
    expect(projection.providerSessions).toEqual([]);
    expect(canDetachThreadProviderSession(projection)).toBe(false);
  });

  it("keeps steering, forking and agent handoff available", () => {
    const projection = buildThreadProjection({
      thread: { ...baseThread, status: "running" },
      turns: [],
      events: [],
    });
    expect(projection.providerSessions[0]?.status).toBe("running");
    expect(
      threadCanSteer(projection, {
        compactCommandIsActive: false,
        compactionRunning: false,
        activeRunId: null,
      }),
    ).toBe(true);
    expect(threadSupportsProviderHandoff(projection)).toBe(true);
    expect(
      canForkProjectedAssistantItem({
        projectedItem: {
          position: 0,
          visibility: "local",
          sourceThreadId: projection.thread.id,
          sourceItemId: "item-1",
          item: { type: "assistant_message", runId: "run-1", status: "completed" },
        } as never,
        capabilities: KINGSCODE_SESSION_CAPABILITIES,
      }),
    ).toBe(true);
    // Resume of an interrupted run stays available.
    expect(KINGSCODE_SESSION_CAPABILITIES.turns.supportsNativeResume).toBeUndefined();
  });
});
