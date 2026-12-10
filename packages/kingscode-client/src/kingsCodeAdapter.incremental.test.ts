import type {
  EphemeralDelta,
  InFlightSnapshot,
  Thread as DaemonThread,
  ThreadEventRecord,
  ThreadSubscribeResult,
  Turn as DaemonTurn,
} from "@kingscode/protocol";
import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  type OrchestrationV2ThreadStreamItem,
} from "@t3tools/contracts";
import {
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { KingsCodeDaemonClient, ThreadSubscriptionCallbacks } from "./daemonClient.ts";
import {
  createKingsCodeRpcSessionLayer,
  buildThreadProjection,
  createIncrementalThreadProjection,
} from "./kingsCodeAdapter.ts";
import { testKingsCodePlatform } from "./kingsCodeAdapter.testkit.ts";
import { makeNativeSubagentThreadId } from "./kingsCodeSubagents.ts";

const TEST_ENVIRONMENT_ID = EnvironmentId.make("11111111-1111-4111-8111-111111111111");

function sampleThread(overrides: Partial<DaemonThread> = {}): DaemonThread {
  return {
    id: "thread-inc-1",
    projectId: "proj-1",
    title: "Incremental Thread",
    provider: "claude_code",
    providerAgentId: "claude-code",
    model: "claude-sonnet-4-6",
    workspaceMode: "worktree",
    runtimeMode: "full-access",
    interactionMode: "default",
    status: "running",
    providerSessionId: "sess-1",
    branch: "main",
    baseRef: null,
    worktreePath: "/repo",
    forkedFromThreadId: null,
    forkedFromTurnId: null,
    lastSeq: 0,
    archived: false,
    createdAtMs: 1_000,
    updatedAtMs: 2_000,
    latestTurnId: null,
    latestTurnStatus: null,
    latestTurnStartedAtMs: null,
    latestTurnFinishedAtMs: null,
    sideChat: false,
    ...overrides,
  };
}

function sampleTurn(overrides: Partial<DaemonTurn> = {}): DaemonTurn {
  return {
    id: "turn-1",
    threadId: "thread-inc-1",
    turnIndex: 1,
    status: "running",
    headSha: null,
    preTurnCommitSha: "abc123",
    preTurnIndexSha: null,
    preTurnRef: "refs/kingscode/checkpoints/thread-inc-1/pre-1",
    postTurnCommitSha: null,
    postTurnRef: null,
    inputTokens: null,
    outputTokens: null,
    contextUsedTokens: null,
    contextWindowTokens: null,
    costUsd: null,
    startedAtMs: 1_100,
    finishedAtMs: null,
    checkpointStatus: null,
    checkpointWarning: null,
    checkpointFiles: [],
    ...overrides,
  };
}

function makeRichEventTimeline(): ThreadEventRecord[] {
  return [
    {
      threadId: "thread-inc-1",
      seq: 1,
      turnId: "turn-1",
      createdAtMs: 1_100,
      event: {
        kind: "user_message",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        message_id: "msg-user-1",
        text: "Investigate performance",
        attachments: [],
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 2,
      turnId: "turn-1",
      createdAtMs: 1_150,
      event: {
        kind: "thinking_completed",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        message_id: "msg-think-1",
        content_index: 0,
        text: "Checking hot paths",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 3,
      turnId: "turn-1",
      createdAtMs: 1_200,
      event: {
        kind: "plan_updated",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        entries: [
          { content: "Profile projection", status: "in_progress", priority: "high" },
          { content: "Add tests", status: "pending", priority: "medium" },
        ],
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 4,
      turnId: "turn-1",
      createdAtMs: 1_250,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        call_id: "call-cmd-1",
        title: "Run benchmark",
        tool_kind: "execute",
        raw_input: { command: "pnpm bench" },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 5,
      turnId: "turn-1",
      createdAtMs: 1_300,
      event: {
        kind: "permission_requested",
        thread_id: "thread-inc-1",
        rule_candidate: null,
        turn_id: "turn-1",
        approval_id: "appr-1",
        tool_name: "bash",
        summary: "Run pnpm bench?",
        payload: { command: "pnpm bench" },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 6,
      turnId: "turn-1",
      createdAtMs: 1_350,
      event: {
        kind: "permission_resolved",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        approval_id: "appr-1",
        status: "approved",
        decision: "allow_once",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 7,
      turnId: "turn-1",
      createdAtMs: 1_400,
      event: {
        kind: "tool_call_updated",
        thread_id: "thread-inc-1",
        raw_output: null,
        title: null,
        turn_id: "turn-1",
        call_id: "call-cmd-1",
        status: "running",
        output: "line 1\n",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 8,
      turnId: "turn-1",
      createdAtMs: 1_450,
      event: {
        kind: "tool_call_finished",
        thread_id: "thread-inc-1",
        raw_output: null,
        turn_id: "turn-1",
        call_id: "call-cmd-1",
        status: "completed",
        output: "line 1\nline 2\n",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 9,
      turnId: "turn-1",
      createdAtMs: 1_500,
      event: {
        kind: "user_input_requested",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        request_id: "req-1",
        message: "Proceed?",
        requested_schema: {
          type: "object",
          properties: { confirm: { type: "string", title: "Confirm" } },
        },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 10,
      turnId: "turn-1",
      createdAtMs: 1_550,
      event: {
        kind: "user_input_resolved",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        request_id: "req-1",
        status: "answered",
        content: { confirm: "yes" },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 11,
      turnId: "turn-1",
      createdAtMs: 1_600,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        call_id: "call-sub-1",
        title: "Task",
        tool_kind: "other",
        raw_input: {
          subagent_type: "Explore",
          description: "Explore files",
          prompt: "Inspect client folder",
        },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 12,
      turnId: "turn-1",
      createdAtMs: 1_650,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        call_id: "call-sub-child-1",
        parent_call_id: "call-sub-1",
        title: "Read daemonClient.ts",
        tool_kind: "read",
        raw_input: { path: "packages/kingscode-client/src/daemonClient.ts" },
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 13,
      turnId: "turn-1",
      createdAtMs: 1_700,
      event: {
        kind: "tool_call_finished",
        thread_id: "thread-inc-1",
        raw_output: null,
        turn_id: "turn-1",
        call_id: "call-sub-1",
        status: "completed",
        output: "Found hot path",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 14,
      turnId: "turn-1",
      createdAtMs: 1_750,
      event: {
        kind: "context_usage",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        used: 12_000,
        size: 200_000,
        cost_usd: 0.05,
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 15,
      turnId: "turn-1",
      createdAtMs: 1_800,
      event: {
        kind: "proposed_plan",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        plan_id: "plan-1",
        markdown: "# Plan\n\n1. Optimize\n2. Verify",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 16,
      turnId: "turn-1",
      createdAtMs: 1_850,
      event: {
        kind: "message_completed",
        thread_id: "thread-inc-1",
        turn_id: "turn-1",
        message_id: "msg-asst-1",
        content_index: 0,
        text: "All done.",
      },
    },
    {
      threadId: "thread-inc-1",
      seq: 17,
      turnId: "turn-1",
      createdAtMs: 1_900,
      event: {
        kind: "turn_completed",
        thread_id: "thread-inc-1",
        stop_reason: "end_turn",
        turn_id: "turn-1",
        finished_at_ms: 1_900,
      },
    },
  ];
}

describe("IncrementalThreadProjection", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps secrets on the secret-card path when bounded replay omits their request event", () => {
    const thread = sampleThread();
    const turn = sampleTurn();
    const projection = buildThreadProjection({
      thread,
      turns: [turn],
      events: [],
      projectRootPath: "/repo",
      inFlight: {
        messages: [],
        pendingApprovals: [],
        pendingUserInputs: [
          {
            id: "secret",
            threadId: thread.id,
            turnId: turn.id,
            message: "Credential requested",
            requestedSchema: { "x-kingscode-secret": { label: "Credential" } },
            status: "pending",
            content: null,
            createdAtMs: 1_200,
            resolvedAtMs: null,
          },
        ],
      },
    });
    expect(projection.turnItems).toEqual([
      expect.objectContaining({
        id: "item-secret-secret",
        type: "secret_request",
        secretStatus: "pending",
      }),
    ]);
    expect(projection.runtimeRequests).toEqual([]);
  });

  it("matches full buildThreadProjection identically after every in-order append without full rebuilds", () => {
    const thread = sampleThread();
    const turns = [sampleTurn()];
    const timeline = makeRichEventTimeline();
    const incremental = createIncrementalThreadProjection(true);

    // Seed with an empty initial snapshot so the fold context is established once.
    incremental.reset([]);
    const emptyInc = incremental.build({ thread, turns, projectRootPath: "/repo" });
    const emptyFull = buildThreadProjection({
      thread,
      turns,
      events: [],
      projectRootPath: "/repo",
    });
    expect(emptyInc).toEqual(emptyFull);
    expect(incremental.getStats()).toEqual({ fullRebuildCount: 1, incrementalFoldCount: 0 });

    for (let index = 0; index < timeline.length; index += 1) {
      const record = timeline[index]!;
      incremental.appendEvent(record);
      const currentTurns =
        record.event.kind === "turn_completed"
          ? [sampleTurn({ status: "completed", finishedAtMs: 1_900 })]
          : turns;
      const currentThread =
        record.event.kind === "turn_completed" ? sampleThread({ status: "idle" }) : thread;

      const incProjection = incremental.build({
        thread: currentThread,
        turns: currentTurns,
        projectRootPath: "/repo",
      });
      const fullProjection = buildThreadProjection({
        thread: currentThread,
        turns: currentTurns,
        events: timeline.slice(0, index + 1),
        projectRootPath: "/repo",
      });

      expect(incProjection).toEqual(fullProjection);
      expect(incremental.getLastAppliedSeq()).toBe(record.seq);
    }

    // Zero additional full rebuilds across all 17 in-order appends.
    expect(incremental.getStats()).toEqual({
      fullRebuildCount: 1,
      incrementalFoldCount: timeline.length,
    });
  });

  it("keeps durable state immutable across repeated streaming inFlight and liveDeltas builds", () => {
    const thread = sampleThread();
    const turns = [sampleTurn()];
    const incremental = createIncrementalThreadProjection(true);
    const seedEvents: ThreadEventRecord[] = [
      {
        threadId: thread.id,
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_100,
        event: {
          kind: "tool_call_started",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-stream",
          title: "Stream command",
          tool_kind: "execute",
          raw_input: { command: "tail -f log" },
        },
      },
    ];
    incremental.reset(seedEvents);

    const inFlightWithApproval: InFlightSnapshot = {
      messages: [
        {
          turnId: "turn-1",
          messageId: "msg-live",
          kind: "text",
          contentIndex: 0,
          text: "Streaming ",
        },
      ],
      pendingApprovals: [
        {
          id: "ephemeral-appr",
          threadId: thread.id,
          turnId: "turn-1",
          toolName: "bash",
          summary: "Allow?",
          payload: {},
          status: "pending",
          createdAtMs: 1_200,
          resolvedAtMs: null,
          ruleCandidate: null,
        },
      ],
    };
    const deltas1: EphemeralDelta[] = [
      {
        kind: "text_delta",
        thread_id: thread.id,
        offset: 0,
        turn_id: "turn-1",
        message_id: "msg-live",
        content_index: 0,
        text: "chunk 1",
      },
      {
        kind: "tool_output_delta",
        thread_id: thread.id,
        content_index: 0,
        offset: 0,
        turn_id: "turn-1",
        call_id: "call-stream",
        chunk: "stdout-1\n",
      },
    ];
    const proj1 = incremental.build({
      thread,
      turns,
      inFlight: inFlightWithApproval,
      liveDeltas: deltas1,
      projectRootPath: "/repo",
    });
    expect(proj1).toEqual(
      buildThreadProjection({
        thread,
        turns,
        events: seedEvents,
        inFlight: inFlightWithApproval,
        liveDeltas: deltas1,
        projectRootPath: "/repo",
      }),
    );

    // Subsequent build with different deltas and cleared pending approvals must not retain stale
    // ephemeral tool output or ephemeral runtime requests from the earlier build.
    const deltas2: EphemeralDelta[] = [
      {
        kind: "tool_output_delta",
        thread_id: thread.id,
        content_index: 0,
        offset: 0,
        turn_id: "turn-1",
        call_id: "call-stream",
        chunk: "stdout-1\nstdout-2\n",
      },
    ];
    const emptyInFlight: InFlightSnapshot = { messages: [], pendingApprovals: [] };
    const proj2 = incremental.build({
      thread,
      turns,
      inFlight: emptyInFlight,
      liveDeltas: deltas2,
      projectRootPath: "/repo",
    });
    expect(proj2).toEqual(
      buildThreadProjection({
        thread,
        turns,
        events: seedEvents,
        inFlight: emptyInFlight,
        liveDeltas: deltas2,
        projectRootPath: "/repo",
      }),
    );
    expect(proj2.runtimeRequests).toHaveLength(0);
    expect(incremental.getStats().fullRebuildCount).toBe(1);
  });

  it("falls back to a full rebuild on out-of-order seq, history prepend, fold-context change, and reset", () => {
    const thread = sampleThread();
    const turns = [sampleTurn()];
    const timeline = makeRichEventTimeline();
    const incremental = createIncrementalThreadProjection(true);

    // Seed with seq 4..8, build once.
    const middleSlice = timeline.slice(3, 8);
    incremental.reset(middleSlice);
    expect(incremental.build({ thread, turns, projectRootPath: "/repo" })).toEqual(
      buildThreadProjection({ thread, turns, events: middleSlice, projectRootPath: "/repo" }),
    );
    expect(incremental.getStats().fullRebuildCount).toBe(1);

    // Out-of-order seq (seq 2 arrives after seq 8): triggers full rebuild and matches full fold.
    const outOfOrderEvent = timeline[1]!;
    incremental.appendEvent(outOfOrderEvent);
    const withOutOfOrder = [outOfOrderEvent, ...middleSlice];
    expect(incremental.build({ thread, turns, projectRootPath: "/repo" })).toEqual(
      buildThreadProjection({ thread, turns, events: withOutOfOrder, projectRootPath: "/repo" }),
    );
    expect(incremental.getStats().fullRebuildCount).toBe(2);

    // History prepend (seq 1 & 3): triggers full rebuild and matches full fold.
    const olderEvents = [timeline[0]!, timeline[2]!];
    incremental.prependHistoryEvents(olderEvents);
    const withHistory = [...olderEvents, ...withOutOfOrder];
    expect(incremental.build({ thread, turns, projectRootPath: "/repo" })).toEqual(
      buildThreadProjection({ thread, turns, events: withHistory, projectRootPath: "/repo" }),
    );
    expect(incremental.getStats().fullRebuildCount).toBe(3);

    // Fold-context change (providerSessionId updates): triggers full rebuild and matches full fold.
    const updatedSessionThread = sampleThread({ providerSessionId: "sess-rotated" });
    expect(
      incremental.build({ thread: updatedSessionThread, turns, projectRootPath: "/repo" }),
    ).toEqual(
      buildThreadProjection({
        thread: updatedSessionThread,
        turns,
        events: withHistory,
        projectRootPath: "/repo",
      }),
    );
    expect(incremental.getStats().fullRebuildCount).toBe(4);

    // Explicit reset replaces the log completely.
    const freshEvents = [timeline[0]!, timeline[15]!];
    incremental.reset(freshEvents);
    expect(incremental.build({ thread, turns, projectRootPath: "/repo" })).toEqual(
      buildThreadProjection({ thread, turns, events: freshEvents, projectRootPath: "/repo" }),
    );
    expect(incremental.getStats().fullRebuildCount).toBe(5);
  });
});

describe("native subagent push subscription", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  function createMockSessionDaemon(input: {
    readonly onSubscribeThread: (
      threadId: string,
      callbacks: ThreadSubscriptionCallbacks,
    ) => () => void;
    readonly onRequest?: (method: string, params: unknown) => unknown;
  }) {
    const mockClient = {
      ensureConnected: async () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (input.onRequest) {
          const handled = input.onRequest(method, params);
          if (handled !== undefined) {
            return handled as T;
          }
        }
        if (method === "system.info") {
          return {
            version: "0.1.0",
            os: "macos",
            arch: "arm64",
            cwd: "/repo",
            hostname: "test",
            daemonPort: 43123,
            dataDir: "/tmp/kc",
          } as T;
        }
        if (method === "system.env_health") {
          return {
            git: {
              name: "git",
              command: "git",
              found: true,
              path: "/usr/bin/git",
              version: "2.45",
              meetsMinimum: true,
              error: null,
            },
            node: {
              name: "node",
              command: "node",
              found: true,
              path: "/usr/bin/node",
              version: "22.0",
              meetsMinimum: true,
              error: null,
            },
            acpAgents: [],
            configuredAgents: [],
          } as T;
        }
        if (method === "system.settings_get") {
          return { settings: { defaultAgentId: "claude-code", acpAgents: [] } } as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: {} } as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeGlobalThreads: () => () => undefined,
      subscribeThread: (threadId: string, callbacks: ThreadSubscriptionCallbacks) =>
        input.onSubscribeThread(threadId, callbacks),
      subscribeTopic: () => () => undefined,
      onConnectionStateChange: () => () => undefined,
      dispose: () => undefined,
    } as unknown as KingsCodeDaemonClient;

    const prepared: PreparedConnection = {
      environmentId: TEST_ENVIRONMENT_ID,
      label: "KingsCode Local",
      httpBaseUrl: "http://127.0.0.1:43123",
      socketUrl: "ws://127.0.0.1:43123/ws",
      httpAuthorization: null,
      target: PrimaryConnectionTarget.make({
        environmentId: TEST_ENVIRONMENT_ID,
        label: "KingsCode Local",
        httpBaseUrl: "http://127.0.0.1:43123",
        wsBaseUrl: "ws://127.0.0.1:43123/ws",
      }),
    };

    return { mockClient, prepared };
  }

  it("streams Claude/Codex native subagent updates via parent push subscription without 2s polling", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    const subscribedThreadIds: string[] = [];
    let parentCallbacks: ThreadSubscriptionCallbacks | null = null;
    let threadGetCalls = 0;

    const { mockClient, prepared } = createMockSessionDaemon({
      onSubscribeThread: (threadId, callbacks) => {
        subscribedThreadIds.push(threadId);
        parentCallbacks = callbacks;
        return () => undefined;
      },
      onRequest: (method) => {
        if (method === "thread.get") {
          threadGetCalls += 1;
        }
        return undefined;
      },
    });

    const parentThread = sampleThread({ id: "parent-1" });
    const parentTurn = sampleTurn({ threadId: "parent-1" });
    const nativeThreadId = makeNativeSubagentThreadId("parent-1", "call-agent-1");
    const received: OrchestrationV2ThreadStreamItem[] = [];

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(prepared);
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: nativeThreadId,
          });
          const fiber = yield* Stream.runForEach(stream, (item) =>
            Effect.sync(() => {
              received.push(item);
            }),
          ).pipe(Effect.forkScoped);

          // Flush Effect's scheduler and microtasks so the forked stream starts.
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          expect(subscribedThreadIds).toEqual(["parent-1"]);
          expect(parentCallbacks).not.toBeNull();

          const initialSnapshot: ThreadSubscribeResult = {
            thread: parentThread,
            turns: [parentTurn],
            events: [
              {
                threadId: "parent-1",
                seq: 1,
                turnId: "turn-1",
                createdAtMs: 1_200,
                event: {
                  kind: "tool_call_started",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-agent-1",
                  title: "Task",
                  tool_kind: "other",
                  raw_input: {
                    subagent_type: "Explore",
                    description: "Search repo",
                    prompt: "Find callers",
                  },
                },
              },
            ],
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 1,
          };
          parentCallbacks!.onInitialSnapshot(initialSnapshot);
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));

          // Advance 10 seconds — previously a 2s interval would have polled 5 times via thread.get.
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(10_000));
          expect(threadGetCalls).toBe(0);

          // Push a completion event on the parent thread: native child updates immediately.
          parentCallbacks!.onEvent(2, {
            kind: "tool_call_finished",
            thread_id: parentThread.id,
            raw_output: null,
            turn_id: "turn-1",
            call_id: "call-agent-1",
            status: "completed",
            output: "Found 3 callers",
          });
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));

          yield* Fiber.interrupt(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, mockClient))),
    );

    const snapshots = received.filter(
      (item): item is Extract<OrchestrationV2ThreadStreamItem, { readonly kind: "snapshot" }> =>
        item.kind === "snapshot",
    );
    expect(snapshots).toHaveLength(2);
    expect(snapshots[0]!.projection.runs[0]?.status).toBe("running");
    expect(snapshots[1]!.projection.runs[0]?.status).toBe("completed");
    expect(received.some((item) => item.kind === "synchronized")).toBe(true);
    expect(threadGetCalls).toBe(0);
  });

  it("uses a slow (>= 15s) fallback poll only for external-transcript native subagents while running", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    let parentCallbacks: ThreadSubscriptionCallbacks | null = null;
    let nativeWorkCalls = 0;

    const { mockClient, prepared } = createMockSessionDaemon({
      onSubscribeThread: (_threadId, callbacks) => {
        parentCallbacks = callbacks;
        return () => undefined;
      },
      onRequest: (method) => {
        if (method === "thread.native_child_work") {
          nativeWorkCalls += 1;
          return {
            children: [
              {
                conversationId: "conv-agy-1",
                role: "Researcher",
                prompt: "Check docs",
                model: "flash",
                steps: [],
                truncated: false,
              },
            ],
          };
        }
        return undefined;
      },
    });

    const parentThread = sampleThread({
      id: "parent-agy",
      providerAgentId: "antigravity-acp",
    });
    const parentTurn = sampleTurn({ threadId: "parent-agy" });
    const nativeThreadId = makeNativeSubagentThreadId("parent-agy", "call-agy-1");

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(prepared);
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: nativeThreadId,
          });
          const fiber = yield* Stream.runDrain(stream).pipe(Effect.forkScoped);

          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          parentCallbacks!.onInitialSnapshot({
            thread: parentThread,
            turns: [parentTurn],
            events: [
              {
                threadId: "parent-agy",
                seq: 1,
                turnId: "turn-1",
                createdAtMs: 1_200,
                event: {
                  kind: "tool_call_started",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-agy-1",
                  title: "invoke_subagent",
                  tool_kind: "other",
                  raw_input: { Role: "Researcher", Prompt: "Check docs" },
                },
              },
              {
                threadId: "parent-agy",
                seq: 2,
                turnId: "turn-1",
                createdAtMs: 1_250,
                event: {
                  kind: "tool_call_updated",
                  thread_id: parentThread.id,
                  raw_output: null,
                  title: null,
                  turn_id: "turn-1",
                  call_id: "call-agy-1",
                  status: "running",
                  output: '{"conversationId":"conv-agy-1"}',
                },
              },
            ],
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 2,
          });
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          expect(nativeWorkCalls).toBe(1);

          // At 10s (well past the old 2s interval), no fallback poll has fired yet.
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(10_000));
          expect(nativeWorkCalls).toBe(1);

          // At 15s, exactly one slow fallback poll fires.
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(5_000));
          expect(nativeWorkCalls).toBe(2);

          // Once completed via push, polling stops completely.
          parentCallbacks!.onEvent(3, {
            kind: "tool_call_finished",
            thread_id: parentThread.id,
            raw_output: null,
            turn_id: "turn-1",
            call_id: "call-agy-1",
            status: "completed",
            output: "Done",
          });
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          const callsAfterCompletion = nativeWorkCalls;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(60_000));
          expect(nativeWorkCalls).toBe(callsAfterCompletion);

          yield* Fiber.interrupt(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, mockClient))),
    );
  });

  it("coalesces tool_output_delta, ignores non-tool deltas, and throttles direct parent push rebuilds", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    let parentCallbacks: ThreadSubscriptionCallbacks | null = null;

    const { mockClient, prepared } = createMockSessionDaemon({
      onSubscribeThread: (_threadId, callbacks) => {
        parentCallbacks = callbacks;
        return () => undefined;
      },
    });

    const parentThread = sampleThread({ id: "parent-throttle" });
    const parentTurn = sampleTurn({ threadId: "parent-throttle" });
    const nativeThreadId = makeNativeSubagentThreadId("parent-throttle", "call-agent-1");
    const received: OrchestrationV2ThreadStreamItem[] = [];

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(prepared);
          const stream = session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: nativeThreadId,
          });
          const fiber = yield* Stream.runForEach(stream, (item) =>
            Effect.sync(() => {
              received.push(item);
            }),
          ).pipe(Effect.forkScoped);

          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          expect(parentCallbacks).not.toBeNull();

          parentCallbacks!.onInitialSnapshot({
            thread: parentThread,
            turns: [parentTurn],
            events: [
              {
                threadId: "parent-throttle",
                seq: 1,
                turnId: "turn-1",
                createdAtMs: 1_200,
                event: {
                  kind: "tool_call_started",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-agent-1",
                  title: "Task",
                  tool_kind: "other",
                  raw_input: { subagent_type: "Explore", description: "Run tests", prompt: "Test" },
                },
              },
              {
                threadId: "parent-throttle",
                seq: 2,
                turnId: "turn-1",
                createdAtMs: 1_250,
                event: {
                  kind: "tool_call_started",
                  thread_id: parentThread.id,
                  turn_id: "turn-1",
                  call_id: "call-child-exec",
                  parent_call_id: "call-agent-1",
                  title: "Run tests",
                  tool_kind: "execute",
                  raw_input: { command: "pnpm test" },
                },
              },
            ],
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 2,
          });
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          const snapshotCount = () => received.filter((item) => item.kind === "snapshot").length;
          expect(snapshotCount()).toBe(1);

          // Non-tool deltas alone must not trigger any rebuilds.
          parentCallbacks!.onDeltas([
            {
              kind: "text_delta",
              thread_id: parentThread.id,
              offset: 0,
              turn_id: "turn-1",
              message_id: "msg-parent",
              content_index: 0,
              text: "ignored parent text",
            },
          ]);
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(250));
          expect(snapshotCount()).toBe(1);

          // Burst of tool_output_delta frames coalesces into a single throttled rebuild at 100ms.
          parentCallbacks!.onDeltas([
            {
              kind: "tool_output_delta",
              thread_id: parentThread.id,
              content_index: 0,
              offset: 0,
              turn_id: "turn-1",
              call_id: "call-child-exec",
              chunk: "line-1\n",
            },
          ]);
          parentCallbacks!.onDeltas([
            {
              kind: "tool_output_delta",
              thread_id: parentThread.id,
              content_index: 0,
              offset: 7,
              turn_id: "turn-1",
              call_id: "call-child-exec",
              chunk: "line-2\n",
            },
            {
              kind: "tool_output_delta",
              thread_id: parentThread.id,
              content_index: 0,
              offset: 14,
              turn_id: "turn-1",
              call_id: "call-child-exec",
              chunk: "line-3\n",
            },
          ]);
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(99));
          expect(snapshotCount()).toBe(1);

          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(1));
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          expect(snapshotCount()).toBe(2);

          // Subsequent non-tool delta batch must NOT trigger a rebuild even though liveDeltas is non-empty.
          parentCallbacks!.onDeltas([
            {
              kind: "text_delta",
              thread_id: parentThread.id,
              offset: 0,
              turn_id: "turn-1",
              message_id: "msg-parent",
              content_index: 0,
              text: "more parent text",
            },
          ]);
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(250));
          expect(snapshotCount()).toBe(2);

          // Pending tool delta timer is cancelled and flushed immediately when a durable event arrives.
          parentCallbacks!.onDeltas([
            {
              kind: "tool_output_delta",
              thread_id: parentThread.id,
              content_index: 0,
              offset: 21,
              turn_id: "turn-1",
              call_id: "call-child-exec",
              chunk: "line-4\n",
            },
          ]);
          parentCallbacks!.onEvent(3, {
            kind: "tool_call_finished",
            thread_id: parentThread.id,
            raw_output: null,
            turn_id: "turn-1",
            call_id: "call-child-exec",
            status: "completed",
            output: "line-1\nline-2\nline-3\nline-4\n",
          });
          yield* Effect.yieldNow;
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
          expect(snapshotCount()).toBe(3);

          // Advancing past the throttle window does not emit a duplicate snapshot.
          yield* Effect.promise(() => vi.advanceTimersByTimeAsync(250));
          expect(snapshotCount()).toBe(3);

          yield* Fiber.interrupt(fiber);
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, mockClient))),
    );

    const snapshots = received.filter(
      (item): item is Extract<OrchestrationV2ThreadStreamItem, { readonly kind: "snapshot" }> =>
        item.kind === "snapshot",
    );
    expect(snapshots).toHaveLength(3);
    const secondOutputItem = snapshots[1]!.projection.visibleTurnItems.find(
      (projected) =>
        projected.item.type === "command_execution" &&
        projected.item.id === "item-tool-call-child-exec",
    );
    expect(secondOutputItem?.item.type).toBe("command_execution");
    if (secondOutputItem?.item.type === "command_execution") {
      expect(secondOutputItem.item.output).toBe("line-1\nline-2\nline-3\n");
    }
  });
});
