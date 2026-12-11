import type {
  CommandId,
  ModelSelection,
  OrchestrationV2Command,
  ThreadId,
} from "@t3tools/contracts";

/** Saves a pick on the thread's persisted provider. Another provider waits for the next send. */
export function buildThreadModelSelectionCommand(input: {
  readonly threadId: ThreadId;
  readonly commandId: CommandId;
  readonly currentSelection: ModelSelection;
  readonly nextSelection: ModelSelection;
}): Extract<OrchestrationV2Command, { type: "thread.model-selection.set" }> | null {
  const { threadId, commandId, currentSelection, nextSelection } = input;
  if (currentSelection.instanceId !== nextSelection.instanceId) return null;

  return {
    type: "thread.model-selection.set",
    threadId,
    commandId,
    modelSelection: nextSelection,
  };
}
