/** Translate the current bot run and its shared thread projection into presentation only. */
import type { BotRun } from "@kingscode/protocol";
import { scopeThreadRef } from "@t3tools/client-runtime/environment";
import type { ThreadStructure } from "@t3tools/client-runtime/state/shell";
import { ThreadId } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { useEffect, useMemo, useState } from "react";
import { useAssistantMessageText, useQuietThreadProjection } from "../../state/entities";
import { useBotDirectory } from "./BotDirectory";
import { activeBotRun } from "./botStatus.logic";

interface KingsBotEvent {
  activity: string;
  gesture: string | null;
  cueId: string;
  expression?: string;
  messageId?: string;
  streamLength?: number | undefined;
  contextUsage?: number;
}

const tools = new Set([
  "command_execution",
  "dynamic_tool",
  "file_change",
  "file_search",
  "web_search",
]);

/** Select only items owned by the newest turn of this run. A tool exit never proves success. */
export function deriveKingsBotEvent(
  run: BotRun,
  projection: ThreadStructure | null,
): KingsBotEvent | undefined {
  if (run.status === "queued") return { activity: "Thinking", gesture: null, cueId: run.id };
  if (run.status === "cancelled")
    return { activity: "Idle", gesture: "CancelSettle", cueId: run.id + ":cancelled" };
  if (run.status === "done")
    return { activity: "Success", gesture: "LastLook", cueId: run.id + ":done" };
  if (run.status === "quiet") return { activity: "Idle", gesture: "Nod", cueId: run.id + ":quiet" };
  if (run.status === "failed")
    return { activity: "Error", gesture: "SelfCorrect", cueId: run.id + ":failed" };
  if (!projection || !run.threadId || projection.thread.id !== run.threadId) return undefined;
  const turn = projection.runs.at(-1);
  if (!turn || !(DateTime.toEpochMillis(turn.requestedAt) >= Date.parse(run.startedAt)))
    return undefined;
  const scope = [run.id, run.threadId, turn.id].join(":");
  const providerTurn = projection.providerTurns.find(
    (item) => item.runAttemptId === turn.activeAttemptId,
  );
  const usage = providerTurn?.tokenUsage;
  const contextUsage = usage?.maxTokens
    ? Math.min(1, Math.max(0, usage.usedTokens / usage.maxTokens))
    : 0;
  function phase(activity: string, gesture: string | null, id: string): KingsBotEvent {
    return { activity, gesture, cueId: scope + ":" + id, contextUsage };
  }
  if (turn.status === "interrupted" || turn.status === "cancelled" || turn.status === "rolled_back")
    return phase("Idle", "CancelSettle", "cancel");
  // A finished turn may still be followed by another attempt on this run.
  if (turn.status === "completed" || turn.status === "failed")
    return phase("Thinking", null, "settling");
  const active = projection.turnItems.filter(
    (item) =>
      item.runId === turn.id &&
      (!providerTurn || !item.providerTurnId || item.providerTurnId === providerTurn.id) &&
      (item.status === "running" || item.status === "pending" || item.status === "waiting"),
  );
  for (const item of active) {
    if (
      (item.type === "approval_request" || item.type === "user_input_request") &&
      projection.runtimeRequests.some(
        (request) => request.id === item.requestId && request.status === "pending",
      )
    ) {
      return {
        ...phase("Listening", item.type === "approval_request" ? "PermissionCheck" : null, item.id),
        expression: "Patient",
      };
    }
  }
  for (const item of active) {
    if (item.type === "error" && item.retry)
      return phase("Thinking", "RetryBackoff", item.id + ":" + item.retry.attempt);
    if (item.type === "compaction") return phase("Thinking", "ContextCompact", item.id);
  }
  const child = active.find((item) => item.type === "subagent");
  const tool = active.find((item) => tools.has(item.type));
  if (tool)
    return phase("Coding", child ? "SubagentHandoff" : "ToolCallDispatch", child?.id ?? "tools");
  const stream = active.findLast((item) => item.type === "assistant_message" && item.streaming);
  if (stream)
    return {
      ...phase("Speaking", null, stream.id),
      expression: "TokenStream",
      messageId: stream.id,
    };
  if (child) return phase("Thinking", "SubagentHandoff", child.id);
  return phase("Thinking", "TaskAck", "TaskAck");
}

/** The atom store shares the thread subscription between the dock, cards and open chat. */
export function useKingsBotEvents(botId: string | undefined): KingsBotEvent | undefined {
  const { summaries, offline, environmentId } = useBotDirectory();
  const summary = botId ? summaries.get(botId) : undefined;
  const run = summary && (activeBotRun(summary) ?? summary.runs[0]);
  const ref =
    !offline && run?.threadId && run.status === "running" && environmentId
      ? scopeThreadRef(environmentId, ThreadId.make(run.threadId))
      : null;
  const projection = useQuietThreadProjection(ref)?.projection ?? null;
  const event = useMemo(() => run && deriveKingsBotEvent(run, projection), [run, projection]);
  const text = useAssistantMessageText(ref, event?.messageId);
  const [settled, setSettled] = useState<string | null>(null);
  const end = run?.finishedAt ? Date.parse(run.finishedAt) + 5000 : 0;
  useEffect(() => {
    if (!run || !end || end <= Date.now()) return;
    const timer = window.setTimeout(() => setSettled(run.id), end - Date.now());
    return () => window.clearTimeout(timer);
  }, [run?.id, end]);
  if (offline && botId) return { activity: "Offline", gesture: null, cueId: "offline" };
  if (!event || !run) return undefined;
  if (end && (end <= Date.now() || settled === run.id)) {
    if (run.status === "failed") return undefined;
    if (run.status === "done")
      return { activity: "Idle", gesture: null, cueId: run.id + ":settled" };
    return undefined;
  }
  return { ...event, streamLength: text?.length };
}
