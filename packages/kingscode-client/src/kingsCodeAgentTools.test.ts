import { SecretRequestError } from "@t3tools/contracts";
import type { OrchestrationV2TurnItem, SecretRequestAnswerInput } from "@t3tools/contracts";
import { resolveT3McpToolPresentation } from "@t3tools/shared/t3McpToolPresentation";
import { htmlRenderFromToolItem, sentMessageFromToolItem } from "@t3tools/shared/toolOutput";
import { describe, expect, it } from "vite-plus/test";

import { DaemonRpcError } from "./daemonClient.ts";
import {
  SECRET_SCHEMA_MARKER,
  buildSecretRequestItem,
  kingsCodeToolNameFromTitle,
  presentKingsCodeToolItem,
  readSecretCard,
  requestIdFromSecretItemId,
  resolveSecretRequestItem,
  secretAnswerToDaemonParams,
  secretRequestErrorFrom,
  secretRequestItemId,
} from "./kingsCodeAgentTools.ts";

const at = "2026-01-01T00:00:00.000Z";

const secretSchema = (card: unknown) => ({
  type: "object",
  properties: {},
  [SECRET_SCHEMA_MARKER]: card,
});

function pendingCard(card: NonNullable<ReturnType<typeof readSecretCard>>) {
  return buildSecretRequestItem(
    {
      id: secretRequestItemId("req-1") as never,
      threadId: "thread-1" as never,
      runId: null,
      nodeId: "node-1" as never,
      providerThreadId: null as never,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      title: null,
      startedAt: at as never,
      completedAt: null,
      updatedAt: at as never,
    },
    card,
  );
}

describe("secret request cards", () => {
  it("reads the card a request_secret call stored and ignores ordinary questions", () => {
    expect(readSecretCard({ type: "object", properties: { a: { type: "string" } } })).toBeNull();
    expect(readSecretCard(secretSchema({ reason: "no label" }))).toBeNull();
    expect(
      readSecretCard(
        secretSchema({
          label: "GitHub token",
          reason: "to push",
          url: "https://github.com/settings/tokens",
          fields: [
            { name: "user", label: "User", secret: false },
            { name: "pass", label: "Password" },
            { label: "dropped: no name" },
          ],
        }),
      ),
    ).toEqual({
      label: "GitHub token",
      reason: "to push",
      delivery: "file",
      url: "https://github.com/settings/tokens",
      fields: [
        { name: "user", label: "User", secret: false },
        { name: "pass", label: "Password" },
      ],
    });
  });

  it("keeps an agent's own card delivering to that agent", () => {
    expect(
      readSecretCard(secretSchema({ label: "Token", reason: "API token?", delivery: "agent" })),
    ).toMatchObject({ delivery: "agent" });
    expect(
      readSecretCard(secretSchema({ label: "Token", reason: "API token?", delivery: "other" })),
    ).toMatchObject({ delivery: "file" });
  });

  it("builds a pending card and resolves it to saved, declined or cancelled", () => {
    const card = readSecretCard(secretSchema({ label: "Key", reason: "deploy" }));
    expect(card).not.toBeNull();
    const pending = pendingCard(card!);
    expect(pending).toMatchObject({ type: "secret_request", secretStatus: "pending" });
    const statuses = [
      ["answered", "saved", "completed"],
      ["declined", "declined", "cancelled"],
      ["cancelled", "cancelled", "cancelled"],
      ["expired", "cancelled", "cancelled"],
    ] as const;
    for (const [daemonStatus, secretStatus, status] of statuses) {
      expect(resolveSecretRequestItem(pending, daemonStatus, at as never)).toMatchObject({
        secretStatus,
        status,
      });
    }
    const other = { type: "assistant_message" } as unknown as OrchestrationV2TurnItem;
    expect(resolveSecretRequestItem(other, "answered", at as never)).toBe(other);
  });

  it("round-trips the item id and the answer into the daemon's RPC", () => {
    expect(requestIdFromSecretItemId(secretRequestItemId("req-9"))).toBe("req-9");
    expect(requestIdFromSecretItemId("item-tool-x")).toBeNull();
    const base = { threadId: "thread-1", turnItemId: secretRequestItemId("req-9") };
    const answer = (value: unknown) => value as SecretRequestAnswerInput;
    expect(
      secretAnswerToDaemonParams(answer({ ...base, answer: { type: "save", secret: "tok" } })),
    ).toEqual({ threadId: "thread-1", requestId: "req-9", action: "save", values: { "": "tok" } });
    expect(
      secretAnswerToDaemonParams(
        answer({ ...base, answer: { type: "save", values: { user: "a", pass: "b" } } }),
      ),
    ).toMatchObject({ action: "save", values: { user: "a", pass: "b" } });
    expect(secretAnswerToDaemonParams(answer({ ...base, answer: { type: "decline" } }))).toEqual({
      threadId: "thread-1",
      requestId: "req-9",
      action: "decline",
    });
    expect(() =>
      secretAnswerToDaemonParams(
        answer({
          ...base,
          answer: { type: "reference", reference: { provider: "p", reference: "r" } },
        }),
      ),
    ).toThrow(SecretRequestError);
    expect(() =>
      secretAnswerToDaemonParams(
        answer({ threadId: "t", turnItemId: "item-x", answer: { type: "decline" } }),
      ),
    ).toThrow(SecretRequestError);
  });

  it("maps daemon errors to the card's failure reasons without leaking the value", () => {
    expect(
      secretRequestErrorFrom(new DaemonRpcError({ code: "not_found", message: "x" })).reason,
    ).toBe("not_found");
    expect(
      secretRequestErrorFrom(new DaemonRpcError({ code: "agent_stopped", message: "x" })).reason,
    ).toBe("agent_stopped");
    expect(
      secretRequestErrorFrom(new DaemonRpcError({ code: "invalid_params", message: "x" })).reason,
    ).toBe("fields_mismatch");
    expect(secretRequestErrorFrom(new Error("boom hunter2")).reason).toBe("store_failed");
  });
});

describe("KingsCode tool calls", () => {
  const command = (title: string, output?: string): OrchestrationV2TurnItem =>
    ({
      id: "item-tool-1",
      threadId: "thread-1",
      runId: null,
      nodeId: "node-1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "completed",
      title,
      startedAt: at,
      completedAt: at,
      updatedAt: at,
      type: "command_execution",
      input: title,
      ...(output === undefined ? {} : { output }),
      outputIndicatesFailure: false,
    }) as unknown as OrchestrationV2TurnItem;

  it("finds the tool name in Claude's and ACP agents' titles", () => {
    expect(kingsCodeToolNameFromTitle("mcp__kingscode__request_secret")).toBe(
      "mcp__kingscode__request_secret",
    );
    expect(kingsCodeToolNameFromTitle("mcp__kingscode__request_secret: https://x.dev")).toBe(
      "mcp__kingscode__request_secret",
    );
    expect(kingsCodeToolNameFromTitle("kingscode.send_to_user")).toBe("kingscode.send_to_user");
    expect(kingsCodeToolNameFromTitle("Tool: kingscode/send_to_user")).toBe(
      "kingscode/send_to_user",
    );
    expect(kingsCodeToolNameFromTitle("kingscode_request_secret")).toBe("request_secret");
    expect(kingsCodeToolNameFromTitle("html_render")).toBe("html_render");
    expect(kingsCodeToolNameFromTitle("mcp__kingscode__html_render")).toBe(
      "mcp__kingscode__html_render",
    );
    expect(kingsCodeToolNameFromTitle("mcp__kingscode__html_render: Architecture")).toBe(
      "mcp__kingscode__html_render",
    );
    expect(kingsCodeToolNameFromTitle("kingscode.html_render")).toBe("kingscode.html_render");
    expect(kingsCodeToolNameFromTitle("Tool: kingscode/html_render")).toBe("kingscode/html_render");
    expect(kingsCodeToolNameFromTitle("kingscode_html_render: Chart")).toBe("html_render");
    expect(kingsCodeToolNameFromTitle("Bash: ls")).toBeNull();
    expect(kingsCodeToolNameFromTitle("mcp__other__request_secret")).toBeNull();
    expect(kingsCodeToolNameFromTitle("mcp__other__html_render")).toBeNull();
  });

  it("presents html_render as a dynamic tool whose output resolves an HtmlRenderReference", () => {
    const output = JSON.stringify({
      htmlRender: { attachmentId: "blob-123", title: "Architecture", height: 420 },
    });
    const item = presentKingsCodeToolItem(command("mcp__kingscode__html_render", output), {
      title: "Architecture",
      html: "<div>Diagram</div>",
      height: 420,
    });
    expect(item).toMatchObject({
      type: "dynamic_tool",
      toolName: "mcp__kingscode__html_render",
      input: { title: "Architecture", html: "<div>Diagram</div>", height: 420 },
      output,
    });
    expect(resolveT3McpToolPresentation("mcp__kingscode__html_render")?.displayName).toBe(
      "Render an HTML page",
    );
    if (item.type !== "dynamic_tool") throw new Error("expected a dynamic tool");
    expect(htmlRenderFromToolItem(item)).toEqual({
      attachmentId: "blob-123",
      title: "Architecture",
      height: 420,
    });
  });

  it("presents a call as a dynamic tool with T3's name, input and the agent's own words", () => {
    const output = JSON.stringify({ sentMessage: "Build **done**", delivered: true });
    const item = presentKingsCodeToolItem(command("mcp__kingscode__send_to_user", output), {
      message: "Build **done**",
    });
    expect(item).toMatchObject({
      type: "dynamic_tool",
      toolName: "mcp__kingscode__send_to_user",
      input: { message: "Build **done**" },
      output,
    });
    expect(resolveT3McpToolPresentation("mcp__kingscode__send_to_user")?.displayName).toBe(
      "Send a message",
    );
    if (item.type !== "dynamic_tool") throw new Error("expected a dynamic tool");
    expect(sentMessageFromToolItem(item)).toBe("Build **done**");
  });

  it("leaves other tool calls as they are", () => {
    const bash = command("Bash: ls");
    expect(presentKingsCodeToolItem(bash, { command: "ls" })).toBe(bash);
  });
});
