// Builds stable, printable timeline rows from the daemon's projected items.
import { acpToolCallInputSummary } from "@kingscode/client/kingsCodeToolPresentation";
import { deriveThreadCheckpointSummaries } from "@t3tools/client-runtime/state/thread-checkpoints";
import { turnChanges } from "@t3tools/client-runtime/state/thread-repositories";
import {
  turnItemDetailRevision,
  turnItemNeedsDetailFetch,
  turnItemOutputText,
} from "@t3tools/client-runtime/work-log/item-detail";
import type {
  OrchestrationV2GetTurnItemInput,
  OrchestrationV2ThreadProjection,
  OrchestrationV2TurnItem,
  OrchestrationV2UserInputQuestion,
  ProviderApprovalOption,
  RunId,
  RuntimeRequestId,
} from "@t3tools/contracts";
import type { HtmlRenderReference } from "@t3tools/shared/htmlRender";
import { deriveToolActivityPresentation, dynamicToolTitle } from "@t3tools/shared/toolActivity";
import { htmlRenderFromToolItem, sentMessageFromToolItem } from "@t3tools/shared/toolOutput";

type ToolItem = Extract<
  OrchestrationV2TurnItem,
  { type: "command_execution" | "dynamic_tool" | "file_change" | "file_search" | "web_search" }
>;
type MessageItem = Extract<OrchestrationV2TurnItem, { type: "user_message" | "assistant_message" }>;
type TodoItem = Extract<OrchestrationV2TurnItem, { type: "todo_list" }>;

export type ToolRow = {
  readonly kind: "tool";
  readonly key: string;
  readonly type: ToolItem["type"];
  readonly title: string;
  readonly summary: string;
  readonly status: ToolItem["status"];
  readonly output?: string;
  readonly referenceText?: string;
  readonly detail?: OrchestrationV2GetTurnItemInput & { readonly type: ToolItem["type"] };
};

type ToolGroup = {
  readonly kind: "toolGroup";
  readonly key: string;
  readonly tools: ToolRow[];
};

export type ResponseRow = {
  readonly kind: "response";
  readonly key: string;
  readonly title: string;
  readonly prompts: readonly string[];
} & (
  | {
      readonly type: "approval";
      readonly requestId: RuntimeRequestId;
      readonly options?: readonly ProviderApprovalOption[];
      readonly canRespond: boolean;
    }
  | {
      readonly type: "question";
      readonly requestId: RuntimeRequestId;
      readonly questions: readonly OrchestrationV2UserInputQuestion[];
      readonly canRespond: boolean;
    }
  | {
      readonly type: "secret";
      readonly item: Extract<OrchestrationV2TurnItem, { type: "secret_request" }>;
    }
  | { readonly type: "unavailable" }
);

export type TimelineRow =
  | { readonly kind: "message"; readonly key: string; readonly item: MessageItem }
  /** Text an agent showed with `send_to_user`, which reads as its own words, as on desktop. */
  | { readonly kind: "sentMessage"; readonly key: string; readonly text: string }
  | { readonly kind: "htmlRender"; readonly key: string; readonly reference: HtmlRenderReference }
  | {
      readonly kind: "plan";
      readonly key: string;
      readonly markdown: string;
      readonly streaming: boolean;
    }
  | {
      readonly kind: "todo";
      readonly key: string;
      readonly steps: TodoItem["steps"];
      readonly explanation?: string;
    }
  | {
      readonly kind: "notice";
      readonly key: string;
      readonly text: string;
      readonly tone: "info" | "warning" | "error";
    }
  | {
      readonly kind: "changes";
      readonly key: string;
      readonly runId: RunId;
      readonly count: number;
    }
  | ToolRow
  | ToolGroup
  | ResponseRow;

function presentTool(item: ToolItem, key: string): ToolRow {
  let title: string;
  let summary: string;
  let output: string | undefined;
  switch (item.type) {
    case "command_execution":
      title = item.title?.trim() || "Command";
      summary = item.input.trim();
      output = item.output;
      break;
    case "dynamic_tool": {
      title =
        dynamicToolTitle(item.toolName, item.input, item.title) ??
        (item.title?.trim() || item.toolName || "Tool call");
      const input = acpToolCallInputSummary({
        title,
        toolKind: item.toolNonExecutionKind ?? "",
        rawInput: item.input,
      });
      const presentation = deriveToolActivityPresentation({
        title,
        detail: input,
        data: { input: item.input, toolName: item.toolName },
      });
      summary = presentation.detail ?? presentation.summary;
      output = typeof item.output === "string" ? item.output : undefined;
      break;
    }
    case "file_change":
      title = item.title?.trim() || "File change";
      summary = item.fileName;
      output = item.diffStr;
      break;
    case "file_search":
      title = item.title?.trim() || "File search";
      summary = item.pattern ?? "";
      break;
    case "web_search":
      title = item.title?.trim() || "Web search";
      summary = item.patterns?.join(", ") ?? "";
      break;
  }
  const referenceText =
    item.type === "dynamic_tool" && item.toolName?.endsWith("peer_thread_launch")
      ? (turnItemOutputText(item) ?? undefined)
      : undefined;
  return {
    kind: "tool",
    key,
    type: item.type,
    title,
    summary,
    status: item.status,
    output,
    referenceText,
  };
}

/** Reads pending cards even when the request items are outside the visible history window. */
export function buildResponseRows(
  projection: Pick<OrchestrationV2ThreadProjection, "runtimeRequests" | "turnItems">,
) {
  const pending = new Map(
    projection.runtimeRequests
      .filter(
        ({ status, kind }) =>
          status === "pending" && kind !== "dynamic_tool_call" && kind !== "auth_refresh",
      )
      .map((request) => [request.id, request]),
  );
  const rows: ResponseRow[] = [];
  // A bounded projection can keep an outstanding request outside the visible window.
  for (const item of projection.turnItems) {
    if (item.type === "approval_request" || item.type === "user_input_request") {
      const request = pending.get(item.requestId);
      if (!request) continue;
      pending.delete(item.requestId);
      const base = {
        kind: "response",
        key: `response:${item.requestId}`,
        requestId: item.requestId,
      } as const;
      rows.push({
        ...base,
        ...(item.type === "approval_request"
          ? {
              type: "approval" as const,
              title: "Approval requested",
              prompts: [item.prompt || item.reason || item.title || "An action needs approval."],
              options: item.options,
              canRespond: request.responseCapability.type === "live",
            }
          : {
              type: "question" as const,
              title: "Question from the assistant",
              prompts: item.questions.map(({ question }) => question),
              questions: item.questions,
              canRespond: request.responseCapability.type !== "not_resumable",
            }),
      });
    } else if (item.type === "secret_request" && item.secretStatus === "pending") {
      rows.push({
        kind: "response",
        type: "secret",
        key: `secret:${item.id}`,
        title: `Secret requested · ${item.label}`,
        prompts: item.reason ? [item.reason] : [],
        item,
      });
    } else if (item.type === "link_request" && item.linkStatus === "pending") {
      rows.push({
        kind: "response",
        type: "unavailable",
        key: `link:${item.id}`,
        title: "Machine link requested",
        prompts: item.reason ? [item.reason] : [],
      });
    }
  }
  for (const { id, kind, responseCapability } of pending.values()) {
    const isInput = kind === "user_input" || kind === "mcp-elicitation";
    rows.push({
      kind: "response",
      key: `response:${id}`,
      title: isInput ? "Input requested" : "Approval requested",
      prompts: [],
      ...(isInput
        ? { type: "unavailable" }
        : { type: "approval", requestId: id, canRespond: responseCapability.type === "live" }),
    });
  }
  return rows;
}

/** Preserves projected order, grouping tools and showing changes at the end of visible turns. */
export function buildTimelineRows(
  projection: Pick<
    OrchestrationV2ThreadProjection,
    | "visibleTurnItems"
    | "runs"
    | "checkpoints"
    | "checkpointScopes"
    | "messages"
    | "runtimeRequests"
    | "turnItems"
  > & { readonly thread: Pick<OrchestrationV2ThreadProjection["thread"], "id"> },
): TimelineRow[] {
  const rows: TimelineRow[] = [];
  const completedRuns = new Set(
    projection.runs.filter(({ status }) => status === "completed").map(({ id }) => id),
  );
  const fileCounts = new Map<RunId, number>();
  for (const checkpoint of deriveThreadCheckpointSummaries(projection)) {
    if (completedRuns.has(checkpoint.runId)) {
      const { count } = turnChanges(checkpoint).totals;
      if (count > 0) fileCounts.set(checkpoint.runId, count);
    }
  }
  const lastItemByRun = new Map<RunId, string>();
  for (const { item, sourceThreadId, sourceItemId } of projection.visibleTurnItems) {
    if (
      sourceThreadId === projection.thread.id &&
      item.runId !== null &&
      fileCounts.has(item.runId)
    ) {
      lastItemByRun.set(item.runId, sourceItemId);
    }
  }
  let group: ToolGroup | undefined;
  let groupThreadId: string | undefined;
  let groupRunId: string | null | undefined;
  for (const { item, sourceThreadId, sourceItemId } of projection.visibleTurnItems) {
    const key = `${sourceThreadId}:${sourceItemId}`;
    switch (item.type) {
      case "command_execution":
      case "dynamic_tool":
      case "file_change":
      case "file_search":
      case "web_search": {
        if (item.type === "dynamic_tool" && item.status === "completed") {
          const reference = htmlRenderFromToolItem(item);
          const sentText = reference ? undefined : sentMessageFromToolItem(item);
          if (reference || sentText !== undefined) {
            group = undefined;
            rows.push(
              reference
                ? { kind: "htmlRender", key, reference }
                : { kind: "sentMessage", key, text: sentText ?? "" },
            );
            break;
          }
        }
        if (!group || groupThreadId !== sourceThreadId || groupRunId !== item.runId) {
          group = { kind: "toolGroup", key: `tools:${key}`, tools: [] };
          groupThreadId = sourceThreadId;
          groupRunId = item.runId;
          rows.push(group);
        }
        const tool = presentTool(item, key);
        group.tools.push(
          turnItemNeedsDetailFetch(item)
            ? {
                ...tool,
                detail: {
                  threadId: sourceThreadId,
                  itemId: sourceItemId,
                  revision: turnItemDetailRevision(item),
                  type: item.type,
                },
              }
            : tool,
        );
        break;
      }
      case "user_message":
      case "assistant_message":
        group = undefined;
        rows.push({ kind: "message", key, item });
        break;
      case "proposed_plan":
        group = undefined;
        rows.push({ kind: "plan", key, markdown: item.markdown, streaming: item.streaming });
        break;
      case "todo_list":
        group = undefined;
        rows.push({
          kind: "todo",
          key,
          steps: item.steps,
          ...(item.explanation ? { explanation: item.explanation } : {}),
        });
        break;
      case "error":
        group = undefined;
        rows.push({ kind: "notice", key, text: item.failure.message, tone: "error" });
        break;
      case "system_notice":
        group = undefined;
        rows.push({ kind: "notice", key, text: item.message, tone: item.level ?? "info" });
        break;
      default:
        group = undefined;
    }
    const runId = item.runId;
    if (
      sourceThreadId === projection.thread.id &&
      runId !== null &&
      lastItemByRun.get(runId) === sourceItemId
    ) {
      const count = fileCounts.get(runId) ?? 0;
      if (count > 0) {
        rows.push({ kind: "changes", key: `changes:${runId}`, runId, count });
        group = undefined;
      }
    }
  }
  return rows.concat(buildResponseRows(projection));
}

/** Emits expanded tools as individual virtualized rows while keeping each group key stable. */
export function expandTimelineRows(rows: readonly TimelineRow[], expanded: ReadonlySet<string>) {
  return rows.flatMap((row) =>
    row.kind === "toolGroup" && row.tools.length > 1 && expanded.has(row.key)
      ? [row, ...row.tools]
      : [row],
  );
}

/** Shows active work first, then a failure or interruption anywhere in the group. */
export function getToolGroupStatus(tools: readonly ToolRow[]): ToolRow["status"] {
  const priority = ["waiting", "running", "pending", "failed", "interrupted", "cancelled"] as const;
  return (
    priority.find((status) => tools.some((tool) => tool.status === status)) ??
    tools.at(-1)?.status ??
    "idle"
  );
}

/** Follows live output until the reader moves more than 32 points away from the end. */
export function isNearTimelineBottom(
  offsetY: number,
  viewportHeight: number,
  contentHeight: number,
) {
  return contentHeight - (offsetY + viewportHeight) <= 32;
}
