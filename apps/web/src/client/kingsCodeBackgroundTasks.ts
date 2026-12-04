import type { AgentBackgroundTask } from "@kingscode/protocol";
import { type OrchestrationV2PendingBackgroundTask, TurnItemId } from "@t3tools/contracts";

/** The pending-work kind for an agent's own task type (Claude Code's `local_bash`, …). */
function pendingTaskKind(taskType: string): OrchestrationV2PendingBackgroundTask["kind"] {
  if (taskType === "local_bash") return "command";
  if (taskType === "local_agent") return "subagent";
  if (taskType.includes("monitor")) return "monitor";
  return "background_task";
}

/**
 * The background tasks an agent reported running, as the provider thread's pending background
 * work: what the thread's background-work bar lists once the turn that started them has ended.
 */
export function pendingBackgroundTasksFromAgent(
  tasks: ReadonlyArray<AgentBackgroundTask> | undefined,
): Array<OrchestrationV2PendingBackgroundTask> {
  const pending: Array<OrchestrationV2PendingBackgroundTask> = [];
  for (const task of tasks ?? []) {
    const taskId = task.taskId.trim();
    if (taskId.length === 0) continue;
    const description = task.description.trim();
    const command = task.command?.trim();
    const parentTaskId = task.parentTaskId?.trim();
    const callId = task.callId?.trim();
    pending.push({
      taskId,
      kind: pendingTaskKind(task.taskType),
      ...(description.length > 0 ? { description } : {}),
      ...(command ? { command } : {}),
      ...(parentTaskId ? { parentTaskId } : {}),
      ...(callId ? { itemId: TurnItemId.make(`item-tool-${callId}`), nativeItemId: callId } : {}),
    });
  }
  return pending;
}
