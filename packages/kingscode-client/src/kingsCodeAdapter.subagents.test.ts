import { describe, expect, it } from "vite-plus/test";
import type {
  NativeChildWork,
  Thread as DaemonThread,
  ThreadEventRecord,
  Turn as DaemonTurn,
} from "@kingscode/protocol";
import {
  EnvironmentId,
  NodeId,
  RunId,
  ThreadId,
  type OrchestrationV2Command,
} from "@t3tools/contracts";
import {
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import * as Effect from "effect/Effect";

import {
  createKingsCodeRpcSessionLayer,
  buildNativeSubagentChildProjection,
  buildThreadProjection,
  KINGSCODE_SESSION_CAPABILITIES,
  mapThreadToShell,
} from "./kingsCodeAdapter.ts";
import { testKingsCodePlatform } from "./kingsCodeAdapter.testkit.ts";
import {
  cleanNativeSubagentResult,
  extractNativeConversationId,
  makeNativeSubagentThreadId,
  parseNativeSubagentThreadId,
  readNativeSubagentCall,
} from "./kingsCodeSubagents.ts";
import type { KingsCodeDaemonClient } from "./daemonClient.ts";

const TEST_ENVIRONMENT_ID = EnvironmentId.make("11111111-1111-4111-8111-111111111111");

function sampleThread(overrides: Partial<DaemonThread> = {}): DaemonThread {
  return {
    id: "thread-parent",
    projectId: "project-1",
    title: "Parent thread",
    provider: "acp",
    providerAgentId: "antigravity-acp",
    model: "gemini-4-neon-high",
    providerSessionId: "77f4570a-097b-4bcb-951b-5716f7a7274d",
    workspaceMode: "local",
    runtimeMode: "approval-required",
    interactionMode: "default",
    branch: "main",
    baseRef: "main",
    worktreePath: "/repo",
    status: "idle",
    archived: false,
    lastSeq: 4,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_010_000,
    latestTurnId: "turn-1",
    latestTurnStatus: "completed",
    latestTurnStartedAtMs: 1_700_000_001_000,
    latestTurnFinishedAtMs: 1_700_000_010_000,
    pendingRequestKind: null,
    forkedFromThreadId: null,
    forkedFromTurnId: null,
    sideChat: false,
    organization: null,
    links: null,
    usageLimit: null,
    subagent: null,
    ...overrides,
  };
}

function sampleTurn(overrides: Partial<DaemonTurn> = {}): DaemonTurn {
  return {
    id: "turn-1",
    threadId: "thread-parent",
    turnIndex: 1,
    status: "completed",
    headSha: null,
    preTurnCommitSha: null,
    preTurnIndexSha: null,
    preTurnRef: null,
    postTurnCommitSha: null,
    postTurnRef: null,
    inputTokens: null,
    outputTokens: null,
    contextUsedTokens: null,
    contextWindowTokens: null,
    costUsd: null,
    startedAtMs: 1_700_000_001_000,
    finishedAtMs: 1_700_000_010_000,
    checkpointStatus: null,
    checkpointWarning: null,
    checkpointFiles: [],
    ...overrides,
  };
}

describe("kingsCodeSubagents", () => {
  it("round-trips synthetic provider-native subagent thread IDs safely", () => {
    const id = makeNativeSubagentThreadId("thread-1", "call/with:special chars");
    expect(parseNativeSubagentThreadId(id)).toEqual({
      parentThreadId: "thread-1",
      callId: "call/with:special chars",
    });
    expect(parseNativeSubagentThreadId("regular-thread-id")).toBeNull();
  });

  it("detects Claude Task, Antigravity invoke_subagent, and Codex spawn_agent calls while ignoring web-fetch", () => {
    expect(
      readNativeSubagentCall("Run invoke_subagent", {
        TypeName: "research",
        Role: '"Frontend Subagent Researcher"',
        Prompt: "Inspect all subagent UI components",
        Model: '"flash"',
      }),
    ).toEqual({
      title: "Frontend Subagent Researcher",
      prompt: "Inspect all subagent UI components",
      model: "flash",
      isAntigravity: true,
    });

    expect(
      readNativeSubagentCall("Run invoke_subagent", {
        TypeName: "self",
        Role: "Helper",
        Prompt: "Check tests",
        Model: "inherit",
      })?.model,
    ).toBeNull();

    expect(
      readNativeSubagentCall("Task", {
        subagent_type: "Explore",
        description: "Find auth routes",
        prompt: "Locate every auth handler",
        model: "haiku",
      }),
    ).toEqual({
      title: "Find auth routes",
      prompt: "Locate every auth handler",
      model: "haiku",
      isAntigravity: false,
    });

    expect(
      readNativeSubagentCall("Task", {
        subagent_type: "web-fetch",
        prompt: "Fetch https://example.com",
      }),
    ).toBeNull();

    expect(
      readNativeSubagentCall("spawn_agent", {
        agent_type: "worker",
        message: "Run the migration tests",
      }),
    ).toEqual({
      title: "worker",
      prompt: "Run the migration tests",
      model: null,
      isAntigravity: false,
    });
  });

  it("extracts Antigravity conversationId and strips raw launch JSON from card results", () => {
    const launchOutput = `Created the following subagent:
{
  "conversationId": "13068a30-3598-413d-9b4d-c13cca10068e",
  "logAbsoluteUri": "file:///tmp/brain/13068a30-3598-413d-9b4d-c13cca10068e/.system_generated/logs/transcript.jsonl"
}
The subagent will send you a message when it has completed its task.`;
    expect(extractNativeConversationId(launchOutput)).toBe("13068a30-3598-413d-9b4d-c13cca10068e");
    expect(cleanNativeSubagentResult(launchOutput, true)).toBeNull();
    expect(cleanNativeSubagentResult("All 12 tests passed.", true)).toBe("All 12 tests passed.");
  });

  it("projects Antigravity invoke_subagent calls into subagent cards, projection.subagents, and read-only child projections", () => {
    const thread = sampleThread();
    const events: ThreadEventRecord[] = [
      {
        threadId: thread.id,
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_700_000_002_000,
        event: {
          kind: "tool_call_started",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-agy-1",
          title: "Run invoke_subagent",
          tool_kind: "execute",
          raw_input: {
            TypeName: "research",
            Role: "Frontend Subagent Researcher",
            Prompt: "Audit all subagent views",
            Model: "flash",
          },
          parent_call_id: null,
        },
      },
      {
        threadId: thread.id,
        seq: 2,
        turnId: "turn-1",
        createdAtMs: 1_700_000_005_000,
        event: {
          kind: "tool_call_finished",
          thread_id: thread.id,
          turn_id: "turn-1",
          call_id: "call-agy-1",
          status: "completed",
          output:
            'Created the following subagent:\n{\n  "conversationId": "13068a30-3598-413d-9b4d-c13cca10068e"\n}',
          raw_output: null,
          images: [],
        },
      },
    ];

    const projection = buildThreadProjection({
      thread,
      turns: [sampleTurn()],
      events,
    });

    expect(projection.subagents).toHaveLength(1);
    const subagent = projection.subagents[0]!;
    const expectedChildId = makeNativeSubagentThreadId(thread.id, "call-agy-1");
    expect(subagent.origin).toBe("provider_native");
    expect(subagent.title).toBe("Frontend Subagent Researcher");
    expect(subagent.prompt).toBe("Audit all subagent views");
    expect(subagent.model).toBe("flash");
    expect(subagent.childThreadId).toBe(expectedChildId);
    expect(subagent.providerThreadId).toBe("13068a30-3598-413d-9b4d-c13cca10068e");
    expect(subagent.nativeTaskRef?.nativeId).toBe("13068a30-3598-413d-9b4d-c13cca10068e");
    expect(subagent.result).toBeNull();

    const card = projection.turnItems.find((item) => item.type === "subagent");
    expect(card?.type).toBe("subagent");
    if (card?.type !== "subagent") throw new Error("expected subagent card");
    expect(card.title).toBe("Frontend Subagent Researcher");
    expect(card.childThreadId).toBe(expectedChildId);

    const nativeWork: NativeChildWork = {
      conversationId: "13068a30-3598-413d-9b4d-c13cca10068e",
      role: "Frontend Subagent Researcher",
      prompt: "Audit all subagent views",
      model: "gemini-4-hydrogen-tiered-high",
      truncated: false,
      steps: [
        {
          index: 0,
          type: "SYSTEM_MESSAGE",
          status: "DONE",
          text: "Audit all subagent views",
          toolCalls: [],
        },
        {
          index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          text: "Checking ThreadRelationshipsControl.tsx",
          toolCalls: [{ name: "read_file", input: "Path=/repo/ThreadRelationshipsControl.tsx" }],
        },
        {
          index: 2,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          text: "Completed frontend audit.",
          toolCalls: [],
        },
      ],
    };

    const childProjection = buildNativeSubagentChildProjection({
      parentProjection: projection,
      callId: "call-agy-1",
      nativeWork,
    });
    expect(childProjection).not.toBeNull();
    expect(childProjection!.thread.creationSource).toBe("provider");
    expect(childProjection!.thread.lineage).toEqual({
      parentThreadId: ThreadId.make(thread.id),
      relationshipToParent: "subagent",
      rootThreadId: ThreadId.make(thread.id),
    });
    expect(childProjection!.thread.modelSelection.model).toBe("gemini-4-hydrogen-tiered-high");
    expect(childProjection!.messages.map((m) => [m.role, m.text])).toEqual([
      ["user", "Audit all subagent views"],
      ["assistant", "Completed frontend audit."],
    ]);
    expect(
      childProjection!.turnItems.some(
        (item) => item.type === "command_execution" && item.title === "read_file",
      ),
    ).toBe(true);
  });

  it("projects persisted app_owned delegated subagent children onto parent projections and thread shells", () => {
    const parent = sampleThread();
    const child = sampleThread({
      id: "thread-child-1",
      title: "Audit auth module",
      providerAgentId: "claude-code",
      provider: "claude_code",
      model: "claude-sonnet-4-5",
      status: "running",
      latestTurnId: "turn-child-1",
      latestTurnStatus: "running",
      subagent: {
        parentThreadId: parent.id,
        taskId: "task-123",
        parentTurnId: "turn-1",
        prompt: "Audit the auth module",
        role: "research",
        resultSummary: null,
      },
    });

    const childShell = mapThreadToShell(child, 0);
    expect(childShell.createdBy).toBe("agent");
    expect(childShell.creationSource).toBe("mcp");
    expect(childShell.lineage).toEqual({
      parentThreadId: ThreadId.make(parent.id),
      relationshipToParent: "subagent",
      rootThreadId: ThreadId.make(parent.id),
    });

    const projection = buildThreadProjection({
      thread: parent,
      turns: [sampleTurn()],
      events: [],
      subagentChildren: [child],
    });

    expect(projection.subagents).toHaveLength(1);
    expect(projection.subagents[0]).toMatchObject({
      id: NodeId.make("task-123"),
      origin: "app_owned",
      childThreadId: ThreadId.make("thread-child-1"),
      status: "running",
      title: "Audit auth module",
      prompt: "Audit the auth module",
    });

    const card = projection.turnItems.find((item) => item.type === "subagent");
    expect(card?.type).toBe("subagent");
    if (card?.type !== "subagent") throw new Error("expected app_owned subagent card");
    expect(card.origin).toBe("app_owned");
    expect(card.subagentId).toBe(NodeId.make("task-123"));
    expect(card.childThreadId).toBe(ThreadId.make("thread-child-1"));
    expect(card.runId).toBe(RunId.make("turn-1"));
  });

  it("defers app_owned subagent cards from turns before historyStartTurnIndex", () => {
    const parent = sampleThread({ latestTurnId: "turn-2" });
    const turn1 = sampleTurn({
      id: "turn-1",
      turnIndex: 1,
      startedAtMs: 1_700_000_001_000,
      finishedAtMs: 1_700_000_005_000,
    });
    const turn2 = sampleTurn({
      id: "turn-2",
      turnIndex: 2,
      startedAtMs: 1_700_000_010_000,
      finishedAtMs: 1_700_000_015_000,
    });
    const olderChild = sampleThread({
      id: "thread-child-old",
      title: "Older subagent",
      createdAtMs: 1_700_000_002_000,
      updatedAtMs: 1_700_000_004_000,
      subagent: {
        parentThreadId: parent.id,
        taskId: "task-old",
        parentTurnId: "turn-1",
        prompt: "Work from turn 1",
        role: "research",
        resultSummary: "Done",
      },
    });
    const turnlessOlderChild = sampleThread({
      id: "thread-child-turnless-old",
      title: "Legacy older subagent",
      createdAtMs: 1_700_000_003_000,
      updatedAtMs: 1_700_000_004_500,
      subagent: {
        parentThreadId: parent.id,
        taskId: "task-turnless-old",
        parentTurnId: null,
        prompt: "Legacy work before turn 2",
        role: "research",
        resultSummary: "Done",
      },
    });
    const loadedChild = sampleThread({
      id: "thread-child-new",
      title: "Loaded subagent",
      createdAtMs: 1_700_000_011_000,
      updatedAtMs: 1_700_000_014_000,
      subagent: {
        parentThreadId: parent.id,
        taskId: "task-new",
        parentTurnId: "turn-2",
        prompt: "Work from turn 2",
        role: "implementation",
        resultSummary: "Done",
      },
    });
    const turn2Events: ThreadEventRecord[] = [
      {
        threadId: parent.id,
        seq: 10,
        turnId: "turn-2",
        createdAtMs: 1_700_000_010_000,
        event: {
          kind: "user_message",
          thread_id: parent.id,
          turn_id: "turn-2",
          message_id: "msg-user-2",
          text: "Are you done?",
          attachments: [],
        },
      },
      {
        threadId: parent.id,
        seq: 11,
        turnId: "turn-2",
        createdAtMs: 1_700_000_012_000,
        event: {
          kind: "message_completed",
          thread_id: parent.id,
          turn_id: "turn-2",
          message_id: "msg-assistant-2",
          content_index: 0,
          text: "Yes.",
        },
      },
    ];

    const projection = buildThreadProjection({
      thread: parent,
      turns: [turn1, turn2],
      events: turn2Events,
      subagentChildren: [olderChild, turnlessOlderChild, loadedChild],
      historyStartTurnIndex: 2,
    });

    // Lineage still knows about all persisted subagents across the thread.
    expect(projection.subagents.map((s) => s.id)).toEqual([
      NodeId.make("task-old"),
      NodeId.make("task-turnless-old"),
      NodeId.make("task-new"),
    ]);
    // Only the subagent belonging to the loaded turn window appears in the timeline.
    expect(
      projection.turnItems
        .filter((item) => item.type === "subagent")
        .map((item) => item.subagentId),
    ).toEqual([NodeId.make("task-new")]);
  });

  it("keeps app_owned subagent cards with their owning turn when delegate_task output is missing", () => {
    const parent = sampleThread({ latestTurnId: "turn-2" });
    const turn1 = sampleTurn({
      id: "turn-1",
      turnIndex: 1,
      startedAtMs: 1_700_000_001_000,
      finishedAtMs: 1_700_000_005_000,
    });
    const turn2 = sampleTurn({
      id: "turn-2",
      turnIndex: 2,
      startedAtMs: 1_700_000_010_000,
      finishedAtMs: 1_700_000_015_000,
    });
    const turn1Child = sampleThread({
      id: "thread-child-turn-1",
      title: "Turn 1 subagent",
      createdAtMs: 1_700_000_002_000,
      updatedAtMs: 1_700_000_004_000,
      subagent: {
        parentThreadId: parent.id,
        taskId: "task-unmatched-1",
        parentTurnId: "turn-1",
        prompt: "Work from turn 1",
        role: "research",
        resultSummary: "Done",
      },
    });
    const events: ThreadEventRecord[] = [
      {
        threadId: parent.id,
        seq: 1,
        turnId: "turn-1",
        createdAtMs: 1_700_000_001_000,
        event: {
          kind: "user_message",
          thread_id: parent.id,
          turn_id: "turn-1",
          message_id: "msg-user-1",
          text: "Start",
          attachments: [],
        },
      },
      {
        threadId: parent.id,
        seq: 2,
        turnId: "turn-1",
        createdAtMs: 1_700_000_004_000,
        event: {
          kind: "message_completed",
          thread_id: parent.id,
          turn_id: "turn-1",
          message_id: "msg-assistant-1",
          content_index: 0,
          text: "Started.",
        },
      },
      {
        threadId: parent.id,
        seq: 3,
        turnId: "turn-2",
        createdAtMs: 1_700_000_010_000,
        event: {
          kind: "user_message",
          thread_id: parent.id,
          turn_id: "turn-2",
          message_id: "msg-user-2",
          text: "Are you done?",
          attachments: [],
        },
      },
      {
        threadId: parent.id,
        seq: 4,
        turnId: "turn-2",
        createdAtMs: 1_700_000_012_000,
        event: {
          kind: "message_completed",
          thread_id: parent.id,
          turn_id: "turn-2",
          message_id: "msg-assistant-2",
          content_index: 0,
          text: "Yes.",
        },
      },
    ];

    const projection = buildThreadProjection({
      thread: parent,
      turns: [turn1, turn2],
      events,
      subagentChildren: [turn1Child],
    });

    expect(projection.turnItems.map((item) => `${item.runId}:${item.type}`)).toEqual([
      "turn-1:user_message",
      "turn-1:assistant_message",
      "turn-1:subagent",
      "turn-2:user_message",
      "turn-2:assistant_message",
    ]);
  });

  it("advertises subagent capabilities on KingsCode sessions", () => {
    expect(KINGSCODE_SESSION_CAPABILITIES.subagents.supportsSubagents).toBe(true);
    expect(KINGSCODE_SESSION_CAPABILITIES.subagents.exposesSubagentThreadIds).toBe(true);
    expect(KINGSCODE_SESSION_CAPABILITIES.subagents.emitsSubagentLifecycle).toBe(true);
    expect(KINGSCODE_SESSION_CAPABILITIES.approvals.approvalsCanOriginateFromSubagents).toBe(true);
  });

  it("wires getNativeChildWork and subagent.stop through the adapter RPCs", async () => {
    const requests: Array<{ method: string; params: unknown }> = [];
    const child = sampleThread({
      id: "thread-child-stop",
      status: "running",
      latestTurnStatus: "running",
      subagent: {
        parentThreadId: "thread-parent",
        taskId: "task-stop-1",
        parentTurnId: "turn-1",
        prompt: "Run checks",
        role: "test",
        resultSummary: null,
      },
    });
    const mockClient: KingsCodeDaemonClient = {
      ensureConnected: async () => undefined,
      resetConnection: () => undefined,
      getState: () => ({ status: "connected", lastError: null, inboundFrames: 0 }),
      onStateChange: () => () => undefined,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        requests.push({ method, params });
        if (method === "system.info") {
          return {
            environmentId: TEST_ENVIRONMENT_ID,
            appName: "KingsCode",
            protocolVersion: 1,
            version: "0.1.0",
            os: "macos",
            arch: "aarch64",
            dataDir: "/tmp/kc",
            newProjectsRoot: null,
          } as T;
        }
        if (method === "system.env_health") {
          return {
            git: {
              name: "git",
              command: "git",
              found: true,
              path: "/usr/bin/git",
              version: "2.40",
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
          return { settings: { defaultAgentId: "opencode", acpAgents: [] } } as T;
        }
        if (method === "system.ui_settings_get") {
          return { settings: {} } as T;
        }
        if (method === "system.keybindings_get") {
          return { rules: [] } as T;
        }
        if (method === "thread.get") {
          return { thread: child, turns: [], pendingApprovals: [] } as T;
        }
        if (method === "thread.native_child_work") {
          return {
            children: [
              {
                conversationId: "conv-1",
                role: "Researcher",
                prompt: "Check docs",
                model: "flash",
                steps: [],
                truncated: false,
              },
            ],
          } as T;
        }
        if (method === "turn.interrupt") {
          return { interrupted: true } as T;
        }
        throw new Error(`Unexpected mock RPC: ${method}`);
      },
      subscribeGlobalThreads: () => () => undefined,
      subscribeThread: () => () => undefined,
      subscribeTopic: () => () => undefined,
      onConnectionChange: () => () => undefined,
      openPtySocket: () => {
        throw new Error("not used");
      },
      close: () => undefined,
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

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(prepared);
          // Prime cachedDaemonThreadsById via getThreadProjection on child.
          yield* session.client["orchestration.getThreadProjection"]({
            threadId: ThreadId.make("thread-child-stop"),
          });
          yield* session.client["orchestration.dispatchCommand"]({
            type: "subagent.stop",
            commandId: "cmd-1" as never,
            threadId: ThreadId.make("thread-parent"),
            runId: RunId.make("turn-1"),
            subagentId: NodeId.make("task-stop-1"),
          } as OrchestrationV2Command);
          return yield* session.client["orchestration.getNativeChildWork"]({
            threadId: ThreadId.make("thread-parent"),
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, mockClient))),
    );

    expect(result.children).toHaveLength(1);
    expect(result.children[0]?.conversationId).toBe("conv-1");
    expect(
      requests.some(
        (r) =>
          r.method === "turn.interrupt" &&
          (r.params as { threadId?: string })?.threadId === "thread-child-stop",
      ),
    ).toBe(true);
  });
});
