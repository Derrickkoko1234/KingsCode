import { describe, expect, it } from "vite-plus/test";
import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  ThreadId,
  TurnItemId,
  WS_METHODS,
} from "@t3tools/contracts";
import {
  resolveViewedImageAsset,
  type WorkLogPresentationEntry,
} from "@t3tools/client-runtime/work-log/presentation";
import { toolGroupAction } from "@t3tools/client-runtime/work-log/presentation";
import { turnItemOutputImages } from "@t3tools/client-runtime/work-log/item-detail";
import {
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import { toolOutputImages } from "@t3tools/shared/toolOutput";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import type {
  EnvHealth,
  SystemInfo,
  Thread,
  ThreadEventRecord,
  ToolOutputImageRef,
  Turn,
} from "@kingscode/protocol";

import type { KingsCodeDaemonClient } from "./daemonClient.ts";
import { createKingsCodeRpcSessionLayer, buildThreadProjection } from "./kingsCodeAdapter.ts";
import { testKingsCodePlatform } from "./kingsCodeAdapter.testkit.ts";
import {
  replaceToolOutputText,
  resolveToolOutputImage,
  toolCallIdFromItemId,
  toolOutputWithImages,
  viewedImagePathFromRead,
} from "./kingsCodeToolImages.ts";

const WORKSPACE = "/Users/test/repo";

function image(blobId: string, mimeType = "image/png"): ToolOutputImageRef {
  return { blobId, mimeType, byteSize: 1024 };
}

const thread: Thread = {
  id: "thread-img",
  projectId: "proj-img",
  title: "Images",
  provider: "claude_code",
  providerAgentId: "claude-code",
  model: "default",
  providerSessionId: "sess-img",
  workspaceMode: "local",
  runtimeMode: "approval-required",
  interactionMode: "default",
  branch: null,
  baseRef: null,
  worktreePath: WORKSPACE,
  status: "idle",
  archived: false,
  lastSeq: 10,
  createdAtMs: 1_700_000_000_000,
  updatedAtMs: 1_700_000_010_000,
  latestTurnId: null,
  latestTurnStatus: null,
  latestTurnStartedAtMs: null,
  latestTurnFinishedAtMs: null,
  sideChat: false,
};

const turns: Turn[] = [
  {
    id: "turn-img",
    threadId: "thread-img",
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
    finishedAtMs: 1_700_000_009_000,
    checkpointStatus: null,
    checkpointWarning: null,
    checkpointFiles: [],
  },
];

let nextSeq = 1;
function toolCall(input: {
  readonly callId: string;
  readonly title: string;
  readonly toolKind: string;
  readonly rawInput: Record<string, unknown>;
  readonly output: string | null;
  readonly images?: ReadonlyArray<ToolOutputImageRef>;
}): ThreadEventRecord[] {
  const base = { threadId: "thread-img", turnId: "turn-img" };
  return [
    {
      ...base,
      seq: nextSeq++,
      createdAtMs: 1_700_000_002_000 + nextSeq,
      event: {
        kind: "tool_call_started",
        thread_id: "thread-img",
        turn_id: "turn-img",
        call_id: input.callId,
        title: input.title,
        tool_kind: input.toolKind,
        raw_input: input.rawInput as never,
      },
    },
    {
      ...base,
      seq: nextSeq++,
      createdAtMs: 1_700_000_002_000 + nextSeq,
      event: {
        kind: "tool_call_finished",
        thread_id: "thread-img",
        turn_id: "turn-img",
        call_id: input.callId,
        status: "completed",
        output: input.output,
        raw_output: null,
        ...(input.images === undefined ? {} : { images: [...input.images] }),
      },
    },
  ];
}

function itemById(events: ThreadEventRecord[], id: string, projectRootPath?: string) {
  const projection = buildThreadProjection({
    thread: { ...thread, worktreePath: projectRootPath === undefined ? WORKSPACE : null },
    turns,
    events,
    ...(projectRootPath === undefined ? {} : { projectRootPath }),
  });
  return projection.turnItems.find((item) => item.id === id);
}

describe("tool output images in the thread projection", () => {
  it("shows an MCP screenshot as a dynamic_tool item whose images the UI can index", () => {
    const events = toolCall({
      callId: "shot",
      title: "mcp__playwright__browser_take_screenshot",
      toolKind: "other",
      rawInput: { filename: "home.png" },
      output: "Took a screenshot of the viewport",
      images: [image("blob-1"), image("blob-2", "image/jpeg")],
    });
    const item = itemById(events, "item-tool-shot");
    expect(item?.type).toBe("dynamic_tool");
    if (item?.type !== "dynamic_tool") return;
    expect(item.title).toBe("mcp__playwright__browser_take_screenshot");
    expect(item.status).toBe("completed");
    expect(item.toolName).toBe("mcp__playwright__browser_take_screenshot");
    expect(item.input).toEqual({ filename: "home.png" });
    expect(item.output).toEqual([
      { type: "text", text: "Took a screenshot of the viewport" },
      { type: "image", mimeType: "image/png" },
      { type: "image", mimeType: "image/jpeg" },
    ]);
    // The UI reads images from `output` and asks for assets by index, in this order.
    expect(toolOutputImages(item.output).map((entry) => entry.mimeType)).toEqual([
      "image/png",
      "image/jpeg",
    ]);
    expect(turnItemOutputImages(item)).toEqual([
      { _tag: "tool-output-image", threadId: "thread-img", itemId: "item-tool-shot", index: 0 },
      { _tag: "tool-output-image", threadId: "thread-img", itemId: "item-tool-shot", index: 1 },
    ]);
    expect(JSON.stringify(item)).not.toContain("base64");
  });

  it("keeps calls without images as command items", () => {
    const events = [
      ...toolCall({
        callId: "ls",
        title: "Bash: ls",
        toolKind: "execute",
        rawInput: { command: "ls" },
        output: "a.txt",
      }),
      ...toolCall({
        callId: "grep",
        title: "Grep: foo",
        toolKind: "search",
        rawInput: { pattern: "foo" },
        output: "x",
        images: [],
      }),
    ];
    expect(itemById(events, "item-tool-ls")?.type).toBe("command_execution");
    // A search is not a command: it shows as T3 Code's search row, not as a shell command.
    const grep = itemById(events, "item-tool-grep");
    expect(grep?.type).toBe("dynamic_tool");
    expect(grep?.title).toBe("Searched foo");
  });

  it("shows a Read of an image inside the workspace through viewedImagePath", () => {
    const path = `${WORKSPACE}/docs/diagram.png`;
    const events = toolCall({
      callId: "read-png",
      title: `Read: ${path}`,
      toolKind: "read",
      rawInput: { file_path: path },
      output: null,
      images: [image("blob-read")],
    });
    const item = itemById(events, "item-tool-read-png");
    expect(item?.type).toBe("dynamic_tool");
    if (item?.type !== "dynamic_tool") return;
    expect(item.viewedImagePath).toBe(path);
    expect(item.toolName).toBe("Read");
    // The UI can resolve that path to a workspace file image.
    expect(
      resolveViewedImageAsset(path, {
        threadId: ThreadId.make("thread-img"),
        workspaceRoot: WORKSPACE,
      }),
    ).not.toBeNull();
    const entry: WorkLogPresentationEntry = {
      id: "e",
      createdAt: "2024-01-01T00:00:00.000Z",
      label: item.title ?? "",
      tone: "tool",
      itemType: "dynamic_tool",
      structuredPayload: item,
      viewedImagePath: path,
    };
    expect(toolGroupAction(entry)).toBe("read");
  });

  it("keeps a Read outside the workspace out of the read presentation, so its images show", () => {
    const events = toolCall({
      callId: "read-outside",
      title: "Read: /tmp/shot.png",
      toolKind: "read",
      rawInput: { file_path: "/tmp/shot.png" },
      output: null,
      images: [image("blob-outside")],
    });
    const item = itemById(events, "item-tool-read-outside");
    expect(item?.type).toBe("dynamic_tool");
    if (item?.type !== "dynamic_tool") return;
    expect(item.viewedImagePath).toBeUndefined();
    expect(item.toolName).toBeNull();
    expect(turnItemOutputImages(item)).toHaveLength(1);
  });

  it("uses the project root when the thread has no worktree", () => {
    const path = `${WORKSPACE}/shot.webp`;
    const events = toolCall({
      callId: "read-root",
      title: `Read: ${path}`,
      toolKind: "read",
      rawInput: { file_path: path },
      output: null,
      images: [image("blob-root", "image/webp")],
    });
    const item = itemById(events, "item-tool-read-root", WORKSPACE);
    expect(item?.type === "dynamic_tool" ? item.viewedImagePath : undefined).toBe(path);
  });

  it("falls back to the call summary when the raw input is empty, and keeps ACP updates' images", () => {
    const events: ThreadEventRecord[] = [
      {
        threadId: "thread-img",
        turnId: "turn-img",
        seq: 100,
        createdAtMs: 1_700_000_003_000,
        event: {
          kind: "tool_call_started",
          thread_id: "thread-img",
          turn_id: "turn-img",
          call_id: "acp-shot",
          title: "Take screenshot",
          tool_kind: "other",
          raw_input: {},
        },
      },
      {
        threadId: "thread-img",
        turnId: "turn-img",
        seq: 101,
        createdAtMs: 1_700_000_003_100,
        event: {
          kind: "tool_call_updated",
          thread_id: "thread-img",
          turn_id: "turn-img",
          call_id: "acp-shot",
          status: "in_progress",
          title: null,
          output: null,
          raw_output: { content: [{ type: "image", mimeType: "image/png", dataOmitted: true }] },
          images: [image("blob-acp")],
        },
      },
      {
        threadId: "thread-img",
        turnId: "turn-img",
        seq: 102,
        createdAtMs: 1_700_000_003_200,
        event: {
          kind: "tool_call_finished",
          thread_id: "thread-img",
          turn_id: "turn-img",
          call_id: "acp-shot",
          status: "completed",
          output: null,
          raw_output: { content: [{ type: "image", mimeType: "image/png", dataOmitted: true }] },
        },
      },
    ];
    const item = itemById(events, "item-tool-acp-shot");
    expect(item?.type).toBe("dynamic_tool");
    if (item?.type !== "dynamic_tool") return;
    expect(item.status).toBe("completed");
    expect(item.input).toBe("Take screenshot");
    // Only the image blocks: the raw output's image stubs are not text.
    expect(item.output).toEqual([{ type: "image", mimeType: "image/png" }]);
  });

  it("leaves a subagent call as a subagent card", () => {
    const events = toolCall({
      callId: "task-1",
      title: "Task: review",
      toolKind: "think",
      rawInput: { subagent_type: "reviewer", prompt: "Review it" },
      output: "done",
      images: [image("blob-task")],
    });
    expect(itemById(events, "item-tool-task-1")?.type).toBe("subagent");
  });
});

describe("tool output image helpers", () => {
  it("lists images after the text and drops an empty text block", () => {
    expect(toolOutputWithImages("hi", [image("a")])).toEqual([
      { type: "text", text: "hi" },
      { type: "image", mimeType: "image/png" },
    ]);
    expect(toolOutputWithImages(undefined, [image("a")])).toEqual([
      { type: "image", mimeType: "image/png" },
    ]);
    expect(toolOutputWithImages("", [])).toEqual([]);
  });

  it("swaps the text of an image output and keeps its images", () => {
    const output = toolOutputWithImages("short", [image("a")]);
    expect(replaceToolOutputText(output, "the full text")).toEqual([
      { type: "text", text: "the full text" },
      { type: "image", mimeType: "image/png" },
    ]);
  });

  it("resolves an index to its image and fails clearly for an unknown index", () => {
    const images = [image("a"), image("b")];
    expect(resolveToolOutputImage(images, 1).blobId).toBe("b");
    expect(() => resolveToolOutputImage(images, 2)).toThrow(
      "Tool output image 2 was not found: the call returned 2 image(s).",
    );
    expect(() => resolveToolOutputImage(undefined, 0)).toThrow("returned 0 image(s)");
  });

  it("reads call ids from tool item ids only", () => {
    expect(toolCallIdFromItemId("item-tool-abc")).toBe("abc");
    expect(toolCallIdFromItemId("item-tool-")).toBeNull();
    expect(toolCallIdFromItemId("item-assistant-1")).toBeNull();
  });

  it("only previews image reads inside the workspace", () => {
    expect(viewedImagePathFromRead("read", { path: `${WORKSPACE}/a.jpg` }, WORKSPACE)).toBe(
      `${WORKSPACE}/a.jpg`,
    );
    expect(viewedImagePathFromRead("read", { file_path: `${WORKSPACE}/a.txt` }, WORKSPACE)).toBe(
      undefined,
    );
    expect(viewedImagePathFromRead("read", { file_path: "/etc/a.png" }, WORKSPACE)).toBe(undefined);
    expect(viewedImagePathFromRead("other", { file_path: `${WORKSPACE}/a.png` }, WORKSPACE)).toBe(
      undefined,
    );
    expect(viewedImagePathFromRead("read", { file_path: `${WORKSPACE}/a.png` }, undefined)).toBe(
      undefined,
    );
  });
});

const TEST_ENVIRONMENT_ID = EnvironmentId.make("11111111-1111-4111-8111-111111111111");

function preparedConnection(): PreparedConnection {
  return {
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
}

function tool(name: string, found = true) {
  return {
    name,
    command: name,
    found,
    path: null,
    version: null,
    meetsMinimum: found,
    error: null,
  };
}

function mockDaemon(rpcCalls: Array<{ method: string; params: unknown }>) {
  const systemInfo: SystemInfo = {
    environmentId: TEST_ENVIRONMENT_ID,
    appName: "KingsCode",
    version: "0.1.0",
    os: "macos",
    arch: "aarch64",
    protocolVersion: 1,
    dataDir: "/tmp/kingscode",
  };
  const envHealth: EnvHealth = {
    loginShell: "/bin/zsh",
    fromCache: false,
    refreshedAtMs: 1_700_000_000_000,
    git: tool("git"),
    claude: tool("claude"),
    gh: tool("gh", false),
    node: tool("node"),
    acpAgents: [],
    configuredAgents: [],
    anthropicApiKeySet: false,
    anthropicBaseUrl: null,
    warnings: [],
    claudeSettingsSources: [],
  };
  return {
    ensureConnected: async () => undefined,
    request: async <T>(method: string, params?: unknown): Promise<T> => {
      rpcCalls.push({ method, params });
      if (method === "system.info") return systemInfo as T;
      if (method === "system.env_health") return envHealth as T;
      if (method === "system.settings_get") {
        return { settings: { defaultAgentId: "opencode", worktreesDir: null, acpAgents: [] } } as T;
      }
      if (method === "system.ui_settings_get") return { settings: null } as T;
      if (method === "thread.tool_output") {
        const { callId } = params as { readonly callId: string };
        return callId === "shot"
          ? ({
              found: true,
              output: "Took a screenshot",
              rawOutput: null,
              truncated: false,
              images: [image("blob-1"), image("blob-2", "image/jpeg")],
            } as T)
          : ({
              found: callId === "no-images",
              output: null,
              rawOutput: null,
              truncated: false,
            } as T);
      }
      if (method === "attachment.create_asset_url") {
        return {
          relativeUrl: "/api/assets/token/blob.png",
          expiresAtMs: 1_700_000_600_000,
          sourcePath: null,
        } as T;
      }
      throw new Error(`Unexpected mock RPC method: ${method}`);
    },
  } as unknown as KingsCodeDaemonClient;
}

describe("assets.createUrl for tool-output-image", () => {
  const createUrl = (
    itemId: string,
    index: number,
    rpcCalls: Array<{ method: string; params: unknown }>,
  ) =>
    Effect.runPromiseExit(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedConnection());
          return yield* session.client[WS_METHODS.assetsCreateUrl]({
            resource: {
              _tag: "tool-output-image",
              threadId: ThreadId.make("thread-img"),
              itemId: TurnItemId.make(itemId),
              index,
            },
          });
        }),
      ).pipe(
        Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, mockDaemon(rpcCalls))),
      ),
    );

  it("resolves the index to the call's blob through the authenticated asset URL", async () => {
    const rpcCalls: Array<{ method: string; params: unknown }> = [];
    const exit = await createUrl("item-tool-shot", 1, rpcCalls);
    expect(Exit.isSuccess(exit)).toBe(true);
    if (Exit.isSuccess(exit)) {
      expect(exit.value).toEqual({
        relativeUrl: "/api/assets/token/blob.png",
        expiresAt: 1_700_000_600_000,
      });
    }
    expect(rpcCalls.filter((call) => call.method.startsWith("thread.tool_output"))).toEqual([
      { method: "thread.tool_output", params: { threadId: "thread-img", callId: "shot" } },
    ]);
    expect(rpcCalls.filter((call) => call.method === "attachment.create_asset_url")).toEqual([
      {
        method: "attachment.create_asset_url",
        params: { attachmentId: "blob-2", disposition: "inline" },
      },
    ]);
  });

  it("fails clearly for an index the call has no image at, without minting a URL", async () => {
    const rpcCalls: Array<{ method: string; params: unknown }> = [];
    const exit = await createUrl("item-tool-shot", 2, rpcCalls);
    expect(Exit.isFailure(exit)).toBe(true);
    expect(Exit.isFailure(exit) ? Cause.pretty(exit.cause) : "").toContain(
      "Tool output image 2 was not found",
    );
    expect(rpcCalls.some((call) => call.method === "attachment.create_asset_url")).toBe(false);
  });

  it("fails for a call without images, an unknown call and a non-tool item", async () => {
    for (const itemId of ["item-tool-no-images", "item-tool-unknown", "item-assistant-1"]) {
      const exit = await createUrl(itemId, 0, []);
      expect(Exit.isFailure(exit)).toBe(true);
    }
  });
});

describe("getTurnItem for an image call whose text spilled", () => {
  it("returns the full text with the same images in the same order", async () => {
    const spilledText = "S".repeat(70_000);
    const events = toolCall({
      callId: "spilled-shot",
      title: "mcp__playwright__browser_snapshot",
      toolKind: "other",
      rawInput: { url: "http://localhost:3000" },
      output: "head\n...[truncated; full output in blob blob-text]",
      images: [image("blob-a"), image("blob-b")],
    });
    const rpcCalls: Array<{ method: string; params: unknown }> = [];
    const base = mockDaemon(rpcCalls);
    const client = {
      ...base,
      request: async <T>(method: string, params?: unknown): Promise<T> => {
        if (method === "thread.get") {
          return { thread, turns, pendingApprovals: [] } as T;
        }
        if (method === "thread.subscribe") {
          return {
            thread,
            turns,
            events,
            inFlight: { messages: [], pendingApprovals: [] },
            lastReplayedSeq: 99,
          } as T;
        }
        if (method === "thread.unsubscribe") return { unsubscribed: true } as T;
        if (method === "thread.tool_output") {
          return { found: true, output: spilledText, rawOutput: null, truncated: false } as T;
        }
        return base.request<T>(method, params);
      },
    } as unknown as KingsCodeDaemonClient;

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const factory = yield* RpcSessionFactory;
          const session = yield* factory.connect(preparedConnection());
          return yield* session.client[ORCHESTRATION_V2_WS_METHODS.getTurnItem]({
            threadId: ThreadId.make("thread-img"),
            itemId: TurnItemId.make("item-tool-spilled-shot"),
          });
        }),
      ).pipe(Effect.provide(createKingsCodeRpcSessionLayer(testKingsCodePlatform, client))),
    );
    expect(result.item?.type).toBe("dynamic_tool");
    if (result.item?.type !== "dynamic_tool") return;
    expect(result.item.output).toEqual([
      { type: "text", text: spilledText },
      { type: "image", mimeType: "image/png" },
      { type: "image", mimeType: "image/png" },
    ]);
    expect(turnItemOutputImages(result.item)).toHaveLength(2);
  });
});
