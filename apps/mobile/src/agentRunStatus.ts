import type { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { getThreadRunStatus } from "./inbox.ts";

type AgentRunEvent =
  | { readonly event: "update"; readonly status: "running" | "needs_action" }
  | { readonly event: "end"; readonly status: "completed" | "failed" };

export type AgentRunProps = {
  readonly status: AgentRunEvent["status"];
  readonly startedAt: number;
};

export function agentRunEvent(
  thread: Pick<
    OrchestrationV2ThreadShell,
    "status" | "activityRunStatus" | "pendingRuntimeRequest"
  >,
): AgentRunEvent | undefined {
  if (thread.pendingRuntimeRequest) return { event: "update", status: "needs_action" };
  switch (getThreadRunStatus(thread)) {
    case "preparing":
    case "starting":
    case "running":
    case "waiting":
      return { event: "update", status: "running" };
    case "completed":
      return { event: "end", status: "completed" };
    case "failed":
    case "interrupted":
      return { event: "end", status: "failed" };
    default:
      return undefined;
  }
}
