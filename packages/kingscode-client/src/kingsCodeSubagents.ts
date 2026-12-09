/**
 * Provider-native and app-owned subagent presentation for KingsCode.
 *
 * - Recognizes native subagent tool calls across providers: Claude Code's `Task`/`Agent`,
 *   Antigravity's `invoke_subagent`, and Codex/ACP `spawn_agent`.
 * - Assigns deterministic, route-safe synthetic child thread IDs to provider-native subagents so
 *   they appear in Thread Details → Lineage (active + Previous agents), render clickable timeline
 *   cards, and open read-only in the side panel with `ProviderSubagentBar` and Antigravity's
 *   "Subagent work" inspector.
 * - Projects persisted daemon delegated subagent threads (`thread.subagent`) as `app_owned`
 *   entries in `projection.subagents` and durable `subagent` turn items.
 */
import type { NativeChildWork, Thread as DaemonThread } from "@kingscode/protocol";
import {
  MessageId,
  NodeId,
  ProviderThreadId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2AppThread,
  type OrchestrationV2Subagent,
  type OrchestrationV2ThreadShell,
  type OrchestrationV2TurnItem,
  type OrchestrationV2TurnItemStatus,
  type ProviderDriverKind,
  type ProviderInstanceId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";

import { isWebFetchAgentCall, stripClaudeAgentReportMarkup } from "./kingsCodeToolPresentation.ts";

const NATIVE_SUBAGENT_PREFIX = "native-subagent--";
const NATIVE_SUBAGENT_CALL_MARKER = "--call--";

/** Metadata extracted from a provider-native subagent tool call's input and title. */
export interface NativeSubagentCallInfo {
  readonly title: string;
  readonly prompt: string;
  readonly model: string | null;
  readonly isAntigravity: boolean;
}

/** Parsed components of a synthetic provider-native subagent child thread ID. */
export interface ParsedNativeSubagentThreadId {
  readonly parentThreadId: string;
  readonly callId: string;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** Antigravity sometimes stores JSON-quoted string values inside tool call args (`"\"flash\""`). */
function unquoteArgString(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (typeof parsed === "string") return parsed;
    } catch {
      // Keep original string if not valid JSON.
    }
  }
  return raw;
}

function readNonEmptyString(
  record: Record<string, unknown>,
  keys: ReadonlyArray<string>,
): string | null {
  for (const key of keys) {
    const raw = record[key];
    if (typeof raw !== "string") continue;
    const unquoted = unquoteArgString(raw).trim();
    if (unquoted.length > 0) return unquoted;
  }
  return null;
}

/** Builds a deterministic, URL-safe synthetic child thread ID for a provider-native subagent call. */
export function makeNativeSubagentThreadId(parentThreadId: string, callId: string): ThreadId {
  return ThreadId.make(
    `${NATIVE_SUBAGENT_PREFIX}${encodeURIComponent(parentThreadId)}${NATIVE_SUBAGENT_CALL_MARKER}${encodeURIComponent(callId)}`,
  );
}

/** Parses a synthetic provider-native subagent thread ID, or returns `null` for ordinary threads. */
export function parseNativeSubagentThreadId(threadId: string): ParsedNativeSubagentThreadId | null {
  if (!threadId.startsWith(NATIVE_SUBAGENT_PREFIX)) return null;
  const rest = threadId.slice(NATIVE_SUBAGENT_PREFIX.length);
  const markerIndex = rest.indexOf(NATIVE_SUBAGENT_CALL_MARKER);
  if (markerIndex <= 0) return null;
  const rawParent = rest.slice(0, markerIndex);
  const rawCall = rest.slice(markerIndex + NATIVE_SUBAGENT_CALL_MARKER.length);
  if (rawCall.length === 0) return null;
  try {
    const parentThreadId = decodeURIComponent(rawParent);
    const callId = decodeURIComponent(rawCall);
    if (!parentThreadId || !callId) return null;
    return { parentThreadId, callId };
  } catch {
    return null;
  }
}

/**
 * Extracts subagent title, prompt, and model from a provider-native subagent tool call, or returns
 * `null` for ordinary tool calls and Claude `web-fetch` agent calls.
 */
export function readNativeSubagentCall(
  title: string,
  rawInput: unknown,
): NativeSubagentCallInfo | null {
  if (!isPlainRecord(rawInput)) {
    return null;
  }
  if (isWebFetchAgentCall(rawInput)) {
    return null;
  }

  // 1. Claude Code `Task` / `Agent` tool calls.
  const subagentType = readNonEmptyString(rawInput, ["subagent_type"]);
  if (subagentType !== null) {
    const prompt = readNonEmptyString(rawInput, ["prompt", "description"]) ?? subagentType;
    const description = readNonEmptyString(rawInput, ["description"]);
    const cleanedTitle = title.trim();
    const resolvedTitle =
      description ??
      (cleanedTitle.length > 0 && !/^(?:run\s+)?(?:task|agent)$/i.test(cleanedTitle)
        ? cleanedTitle
        : subagentType);
    const model = readNonEmptyString(rawInput, ["model"]);
    return {
      title: resolvedTitle,
      prompt,
      model,
      isAntigravity: false,
    };
  }

  // 2. Antigravity `invoke_subagent` tool calls.
  const lowerTitle = title.trim().toLowerCase();
  const agyPrompt = readNonEmptyString(rawInput, ["Prompt"]);
  const agyRole = readNonEmptyString(rawInput, ["Role"]);
  const agyType = readNonEmptyString(rawInput, ["TypeName"]);
  if (
    lowerTitle.includes("invoke_subagent") ||
    (agyPrompt !== null && (agyRole !== null || agyType !== null))
  ) {
    const prompt =
      agyPrompt ??
      readNonEmptyString(rawInput, ["prompt", "description"]) ??
      agyRole ??
      agyType ??
      "Subagent";
    const resolvedTitle =
      agyRole ?? agyType ?? readNonEmptyString(rawInput, ["role", "typeName"]) ?? "Subagent";
    const rawModel = readNonEmptyString(rawInput, ["Model", "model"]);
    const model = rawModel !== null && rawModel.toLowerCase() !== "inherit" ? rawModel : null;
    return {
      title: resolvedTitle,
      prompt,
      model,
      isAntigravity: true,
    };
  }

  // 3. Codex / generic ACP `spawn_agent` calls.
  const agentType = readNonEmptyString(rawInput, ["agent_type"]);
  const spawnPrompt = readNonEmptyString(rawInput, ["message", "prompt", "task"]);
  if (
    (agentType !== null && spawnPrompt !== null) ||
    (lowerTitle.includes("spawn_agent") && spawnPrompt !== null)
  ) {
    const resolvedTitle =
      readNonEmptyString(rawInput, ["role", "nickname", "title"]) ?? agentType ?? "Subagent";
    const model = readNonEmptyString(rawInput, ["model"]);
    return {
      title: resolvedTitle,
      prompt: spawnPrompt,
      model,
      isAntigravity: false,
    };
  }

  return null;
}

const SAFE_CONVERSATION_ID_RE = /^[A-Za-z0-9_-]{1,128}$/;

/** Extracts an Antigravity subagent `conversationId` from tool call output or raw output. */
export function extractNativeConversationId(
  output: string | null | undefined,
  rawOutput?: unknown,
): string | null {
  const fromRaw = findConversationIdInValue(rawOutput);
  if (fromRaw !== null) return fromRaw;
  if (typeof output === "string" && output.length > 0) {
    return findConversationIdInText(output);
  }
  return null;
}

function findConversationIdInValue(value: unknown): string | null {
  if (typeof value === "string") return findConversationIdInText(value);
  if (Array.isArray(value)) {
    for (const entry of value) {
      const found = findConversationIdInValue(entry);
      if (found !== null) return found;
    }
    return null;
  }
  if (!isPlainRecord(value)) return null;
  const direct = value["conversationId"] ?? value["conversation_id"];
  if (typeof direct === "string") {
    const trimmed = direct.trim();
    if (SAFE_CONVERSATION_ID_RE.test(trimmed)) return trimmed;
  }
  for (const child of Object.values(value)) {
    const found = findConversationIdInValue(child);
    if (found !== null) return found;
  }
  return null;
}

function findConversationIdInText(text: string): string | null {
  const match = /"conversationId"\s*:\s*"([A-Za-z0-9_-]{1,128})"/.exec(text);
  return match?.[1] ?? null;
}

const ANTIGRAVITY_LAUNCH_PREFIX = "Created the following subagent:";

/**
 * Cleans provider-native subagent output for card previews. Strips Claude report markup and
 * hides Antigravity's raw `Created the following subagent: { ... }` JSON launch stub.
 */
export function cleanNativeSubagentResult(
  output: string | null | undefined,
  isAntigravity: boolean,
): string | null {
  const cleaned = stripClaudeAgentReportMarkup(output ?? "").trim();
  if (cleaned.length === 0) return null;
  if (isAntigravity && cleaned.includes(ANTIGRAVITY_LAUNCH_PREFIX)) {
    return null;
  }
  return cleaned;
}

/** Maps a turn item status to the corresponding `OrchestrationV2Subagent` status. */
export function subagentStatusFromItemStatus(
  status: OrchestrationV2TurnItemStatus,
): OrchestrationV2Subagent["status"] {
  switch (status) {
    case "idle":
      return "idle";
    case "pending":
      return "pending";
    case "running":
      return "running";
    case "waiting":
      return "waiting";
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
    case "interrupted":
      return "interrupted";
  }
}

/** Maps a persisted daemon child thread's status to `OrchestrationV2Subagent["status"]`. */
export function subagentStatusFromDaemonThread(
  thread: Pick<DaemonThread, "status" | "latestTurnStatus">,
): OrchestrationV2Subagent["status"] {
  switch (thread.status) {
    case "setup_running":
      return "pending";
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "setup_failed":
    case "worktree_missing":
    case "error":
      return "failed";
    case "idle":
      switch (thread.latestTurnStatus) {
        case "running":
          return "running";
        case "completed":
          return "completed";
        case "failed":
          return "failed";
        case "interrupted":
          return "interrupted";
        default:
          return "pending";
      }
  }
}

/** Maps a `OrchestrationV2Subagent["status"]` to a turn item status for timeline cards. */
export function turnItemStatusFromSubagentStatus(
  status: OrchestrationV2Subagent["status"],
): OrchestrationV2TurnItemStatus {
  switch (status) {
    case "idle":
    case "pending":
      return "pending";
    case "running":
      return "running";
    case "waiting":
      return "waiting";
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
    case "interrupted":
      return "interrupted";
  }
}

/** Builds an `OrchestrationV2Subagent` projection entry from a converted `provider_native` item. */
export function buildProviderNativeSubagentRecord(input: {
  readonly item: Extract<OrchestrationV2TurnItem, { readonly type: "subagent" }>;
  readonly info: NativeSubagentCallInfo;
  readonly nativeConversationId: string | null;
}): OrchestrationV2Subagent {
  const { item, info, nativeConversationId } = input;
  return {
    id: item.subagentId,
    threadId: item.threadId,
    runId: item.runId,
    parentNodeId: item.nodeId ?? item.subagentId,
    origin: "provider_native",
    createdBy: "agent",
    driver: item.driver,
    providerInstanceId: item.providerInstanceId,
    providerThreadId:
      nativeConversationId !== null
        ? ProviderThreadId.make(nativeConversationId)
        : item.providerThreadId,
    childThreadId: item.childThreadId,
    nativeTaskRef:
      nativeConversationId !== null
        ? {
            driver: item.driver,
            nativeId: nativeConversationId,
            strength: "weak",
          }
        : null,
    prompt: item.prompt,
    title: item.title,
    model: info.model,
    status: subagentStatusFromItemStatus(item.status),
    ...(item.progress !== undefined ? { progress: item.progress } : {}),
    result: item.result,
    startedAt: item.startedAt,
    completedAt: item.completedAt,
    updatedAt: item.updatedAt,
  };
}

/**
 * Builds both the `OrchestrationV2Subagent` record and the durable `app_owned` timeline item
 * for a persisted delegated subagent child thread.
 */
export function buildAppOwnedSubagentProjection(input: {
  readonly parentThreadId: ThreadId;
  readonly fallbackRunId: RunId | null;
  readonly child: DaemonThread;
  readonly driver: ProviderDriverKind;
  readonly providerInstanceId: ProviderInstanceId;
  readonly ordinal: number;
  readonly utcFromMs: (ms: number) => DateTime.Utc;
}): {
  readonly subagent: OrchestrationV2Subagent;
  readonly item: Extract<OrchestrationV2TurnItem, { readonly type: "subagent" }>;
} | null {
  const meta = input.child.subagent;
  if (!meta) return null;
  const status = subagentStatusFromDaemonThread(input.child);
  const itemStatus = turnItemStatusFromSubagentStatus(status);
  const taskId = NodeId.make(meta.taskId);
  const childThreadId = ThreadId.make(input.child.id);
  const runId = meta.parentTurnId ? RunId.make(meta.parentTurnId) : input.fallbackRunId;
  const startedAt = input.utcFromMs(input.child.latestTurnStartedAtMs ?? input.child.createdAtMs);
  const isTerminal =
    status === "completed" ||
    status === "failed" ||
    status === "cancelled" ||
    status === "interrupted";
  const completedAt = isTerminal
    ? input.utcFromMs(input.child.latestTurnFinishedAtMs ?? input.child.updatedAtMs)
    : null;
  const updatedAt = input.utcFromMs(input.child.updatedAtMs);
  const title = input.child.title.trim() || meta.role?.trim() || "Subagent";
  const prompt = meta.prompt || title;
  const result = meta.resultSummary?.trim() || null;

  const subagent: OrchestrationV2Subagent = {
    id: taskId,
    threadId: input.parentThreadId,
    runId,
    parentNodeId: taskId,
    origin: "app_owned",
    createdBy: "agent",
    driver: input.driver,
    providerInstanceId: input.providerInstanceId,
    providerThreadId: input.child.providerSessionId
      ? ProviderThreadId.make(input.child.providerSessionId)
      : null,
    childThreadId,
    nativeTaskRef: null,
    prompt,
    title,
    model: input.child.model?.trim() || null,
    status,
    result,
    startedAt,
    completedAt,
    updatedAt,
  };

  const item: Extract<OrchestrationV2TurnItem, { readonly type: "subagent" }> = {
    id: TurnItemId.make(`item-subagent-${meta.taskId}`),
    threadId: input.parentThreadId,
    runId,
    nodeId: taskId,
    providerThreadId: subagent.providerThreadId,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.ordinal,
    status: itemStatus,
    title,
    startedAt,
    completedAt,
    updatedAt,
    type: "subagent",
    subagentId: taskId,
    origin: "app_owned",
    driver: input.driver,
    providerInstanceId: input.providerInstanceId,
    childThreadId,
    prompt,
    result,
  };

  return { subagent, item };
}

/**
 * Builds an `OrchestrationV2ThreadShell` for a synthetic provider-native subagent child thread so
 * `getThreadFamily`, `ThreadRelationshipsControl`, and `SideThreadPane` resolve its title, status,
 * and `creationSource: "provider"` consistently.
 */
export function buildNativeSubagentChildShell(input: {
  readonly parentThread: OrchestrationV2AppThread;
  readonly subagent: OrchestrationV2Subagent;
  readonly childThreadId: ThreadId;
  readonly modelOverride?: string | null;
}): OrchestrationV2ThreadShell {
  const { parentThread, subagent, childThreadId } = input;
  const model =
    input.modelOverride?.trim() || subagent.model?.trim() || parentThread.modelSelection.model;
  const isActive =
    subagent.status === "pending" || subagent.status === "running" || subagent.status === "waiting";
  const runId = RunId.make(`run-native-${subagent.id}`);
  const createdAt = subagent.startedAt ?? subagent.updatedAt;
  const callId = parseNativeSubagentThreadId(childThreadId)?.callId ?? subagent.id;
  const shellStatus: OrchestrationV2ThreadShell["status"] =
    subagent.status === "running"
      ? "running"
      : subagent.status === "waiting"
        ? "waiting"
        : subagent.status === "failed"
          ? "failed"
          : subagent.status === "interrupted" || subagent.status === "cancelled"
            ? "interrupted"
            : subagent.status === "pending"
              ? "running"
              : "completed";

  return {
    createdBy: "agent",
    creationSource: "provider",
    id: childThreadId,
    projectId: parentThread.projectId,
    title: subagent.title?.trim() || "Subagent",
    providerInstanceId: subagent.providerInstanceId,
    modelSelection: {
      ...parentThread.modelSelection,
      model,
    },
    runtimeMode: parentThread.runtimeMode,
    interactionMode: parentThread.interactionMode,
    branch: parentThread.branch,
    worktreePath: parentThread.worktreePath,
    lineage: {
      parentThreadId: parentThread.id,
      relationshipToParent: "subagent",
      rootThreadId: parentThread.lineage.rootThreadId,
    },
    forkedFrom: null,
    activeProviderThreadId: subagent.providerThreadId,
    latestRunId: runId,
    latestRunRequestedAt: createdAt,
    latestRunStartedAt: createdAt,
    latestRunCompletedAt: subagent.completedAt,
    activeRunId: isActive ? runId : null,
    activityRunStatus: isActive ? (subagent.status === "waiting" ? "waiting" : "running") : null,
    status: shellStatus,
    pendingRuntimeRequest: null,
    latestVisibleMessage:
      subagent.result === null
        ? null
        : {
            id: MessageId.make(`assistant-native-${callId}`),
            role: "assistant",
            text: subagent.result,
            updatedAt: subagent.completedAt ?? subagent.updatedAt,
          },
    latestUserMessageAt: createdAt,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt,
    updatedAt: subagent.updatedAt,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    unsettledAt: null,
    snoozedUntil: null,
    snoozedAt: null,
    pinnedAt: null,
    pinOrderKey: null,
    activeOrderKey: null,
    autoSettleDisabledAt: null,
    deletedAt: null,
  };
}

/**
 * Turns Antigravity `NativeChildWork` steps into timeline items for a synthetic provider-native
 * subagent child thread so opening the subagent shows its tool calls and planner responses.
 */
export function buildTurnItemsFromNativeChildWork(input: {
  readonly work: NativeChildWork;
  readonly childThreadId: ThreadId;
  readonly runId: RunId;
  readonly providerThreadId: ProviderThreadId | null;
  readonly startedAt: DateTime.Utc;
  readonly updatedAt: DateTime.Utc;
}): {
  readonly items: OrchestrationV2TurnItem[];
  readonly finalAssistantText: string | null;
} {
  const steps = input.work.steps;
  if (!steps || steps.length === 0) {
    return { items: [], finalAssistantText: null };
  }

  const items: OrchestrationV2TurnItem[] = [];
  let finalAssistantText: string | null = null;
  let lastPlannerIdx = -1;
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const step = steps[i];
    if (step && step.type === "PLANNER_RESPONSE" && step.text && step.text.trim().length > 0) {
      lastPlannerIdx = i;
      break;
    }
  }

  for (let i = 0; i < steps.length; i += 1) {
    const step = steps[i];
    if (!step) continue;
    // Step 0 is the prompt already rendered as the user message.
    if (step.index === 0 && (step.type === "USER_INPUT" || step.type === "SYSTEM_MESSAGE")) {
      continue;
    }
    const stepStatus: OrchestrationV2TurnItemStatus =
      step.status === "DONE" ? "completed" : step.status === "CANCELED" ? "cancelled" : "running";

    if (step.type === "PLANNER_RESPONSE") {
      if (step.text && step.text.trim().length > 0) {
        if (i === lastPlannerIdx) {
          finalAssistantText = step.text.trim();
        } else {
          items.push({
            id: TurnItemId.make(`item-native-step-${step.index}-text`),
            threadId: input.childThreadId,
            runId: input.runId,
            nodeId: NodeId.make(`node-native-step-${step.index}`),
            providerThreadId: input.providerThreadId,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: items.length,
            status: stepStatus,
            title: "Thinking",
            startedAt: input.startedAt,
            completedAt: stepStatus === "completed" ? input.updatedAt : null,
            updatedAt: input.updatedAt,
            type: "reasoning",
            text: step.text.trim(),
            streaming: false,
          });
        }
      }
      for (let callIdx = 0; callIdx < step.toolCalls.length; callIdx += 1) {
        const call = step.toolCalls[callIdx];
        if (!call) continue;
        items.push({
          id: TurnItemId.make(`item-native-step-${step.index}-call-${callIdx}`),
          threadId: input.childThreadId,
          runId: input.runId,
          nodeId: NodeId.make(`node-native-step-${step.index}-call-${callIdx}`),
          providerThreadId: input.providerThreadId,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: items.length,
          status: stepStatus,
          title: call.name,
          startedAt: input.startedAt,
          completedAt: stepStatus === "completed" ? input.updatedAt : null,
          updatedAt: input.updatedAt,
          type: "command_execution",
          input: call.input ? `${call.name} ${call.input}` : call.name,
        });
      }
    }
  }

  return { items, finalAssistantText };
}
