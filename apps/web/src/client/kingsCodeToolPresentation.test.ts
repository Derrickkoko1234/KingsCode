import type { OrchestrationV2TurnItem } from "@t3tools/contracts";
import { NodeId, RunId, ThreadId, TurnItemId } from "@t3tools/contracts";
import { DateTime } from "effect";
import { describe, expect, it } from "vite-plus/test";

import {
  acpToolCallInputSummary,
  acpToolNameFromTitle,
  presentAcpToolItem,
  type AcpToolCall,
} from "./kingsCodeToolPresentation";

const WORKSPACE = "/Users/me/project";
const now = DateTime.makeUnsafe(0);

function commandItem(
  call: AcpToolCall,
  extra: Partial<{ status: "running" | "completed" | "failed"; output: string }> = {},
) {
  return {
    id: TurnItemId.make("item-tool-1"),
    threadId: ThreadId.make("thread-1"),
    runId: RunId.make("turn-1"),
    nodeId: NodeId.make("node-tool-1"),
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: extra.status ?? "completed",
    title: call.title,
    startedAt: now,
    completedAt: now,
    updatedAt: now,
    type: "command_execution",
    input: acpToolCallInputSummary(call),
    ...(extra.output === undefined ? {} : { output: extra.output }),
  } as Extract<OrchestrationV2TurnItem, { type: "command_execution" }>;
}

function present(call: AcpToolCall, extra?: Parameters<typeof commandItem>[1]) {
  return presentAcpToolItem(commandItem(call, extra), call, WORKSPACE);
}

describe("ACP tool call presentation", () => {
  it("never puts raw input JSON in a row's summary", () => {
    const call = {
      title: "File pnpm-workspace.yaml",
      toolKind: "read",
      rawInput: { Path: `${WORKSPACE}/pnpm-workspace.yaml` },
    };
    expect(acpToolCallInputSummary(call)).toBe("File pnpm-workspace.yaml");
  });

  it("shows an Antigravity command from its CommandLine input", () => {
    const call = {
      title: 'which wrangler 2>/dev/null || echo "no-wrangler"',
      toolKind: "execute",
      rawInput: {
        CommandLine: 'which wrangler 2>/dev/null || echo "no-wrangler"',
        WaitMsBeforeAsync: 5000,
      },
    };
    const item = present(call);
    expect(item.type).toBe("command_execution");
    if (item.type !== "command_execution") return;
    expect(item.input).toBe('which wrangler 2>/dev/null || echo "no-wrangler"');
  });

  it("keeps Claude Code's Bash command", () => {
    const item = present({
      title: "Bash: ls -la",
      toolKind: "execute",
      rawInput: { command: "ls -la", description: "List files" },
    });
    expect(item.type === "command_execution" && item.input).toBe("ls -la");
  });

  it("shows a read as Read <workspace-relative path>", () => {
    const rawInput = { Path: `${WORKSPACE}/.github/workflows/release.yml`, StartLine: 1 };
    const item = present({ title: "File .github/workflows/release.yml", toolKind: "read", rawInput });
    expect(item.type).toBe("dynamic_tool");
    if (item.type !== "dynamic_tool") return;
    expect(item.title).toBe("Read .github/workflows/release.yml");
    expect(item.toolName).toBe("Read");
    expect(item.input).toEqual(rawInput);
  });

  it("shows an edit as a file change with its replacement", () => {
    const item = present({
      title: "File crates/protocol/src/rpc.rs",
      toolKind: "edit",
      rawInput: {
        Path: `${WORKSPACE}/crates/protocol/src/rpc.rs`,
        Target: "old",
        Replacement: "new",
      },
    });
    expect(item).toMatchObject({
      type: "file_change",
      title: "Edited crates/protocol/src/rpc.rs",
      fileName: "crates/protocol/src/rpc.rs",
      oldStr: "old",
      newStr: "new",
    });
  });

  it("keeps a failed edit's error", () => {
    const item = present(
      {
        title: "Edit: /tmp/a.ts",
        toolKind: "edit",
        rawInput: { file_path: "/tmp/a.ts", old_string: "a", new_string: "b" },
      },
      { status: "failed", output: "String not found" },
    );
    expect(item).toMatchObject({ type: "file_change", diffStr: "String not found" });
  });

  it("shows an agent's own tool by name, its input kept for the details", () => {
    const rawInput = { questions: [{ question: "Where?" }] };
    const item = present({ title: "Run ask_question", toolKind: "other", rawInput });
    expect(item.type).toBe("dynamic_tool");
    if (item.type !== "dynamic_tool") return;
    expect(item.toolName).toBe("ask_question");
    expect(item.title).toBe("Run ask_question");
    expect(item.input).toEqual(rawInput);
  });

  it("labels web searches and fetches", () => {
    expect(
      present({ title: "WebSearch", toolKind: "fetch", rawInput: { query: "t3 code" } }).title,
    ).toBe("Searched the web for t3 code");
    expect(
      present({
        title: '"site:github.com t3code"',
        toolKind: "search",
        rawInput: { query: "site:github.com t3code" },
      }).title,
    ).toBe("Searched site:github.com t3code");
  });

  it("reads tool names from titles", () => {
    expect(acpToolNameFromTitle("Read: /a.ts")).toBe("Read");
    expect(acpToolNameFromTitle("Running manage_task")).toBe("manage_task");
    expect(acpToolNameFromTitle("File docs/a.md")).toBeNull();
  });
});
