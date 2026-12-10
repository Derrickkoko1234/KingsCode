import { resolveComposerDispatchMode } from "@t3tools/client-runtime/state/composer-dispatch";
import type {
  CommandId,
  MessageId,
  OrchestrationV2Command,
  OrchestrationV2ThreadShell,
  ThreadId,
} from "@t3tools/contracts";

/** Keeps stop and follow-up actions available while a run waits for the user or provider. */
export function isActiveRun(status: OrchestrationV2ThreadShell["status"]) {
  return (
    status === "running" || status === "waiting" || status === "starting" || status === "preparing"
  );
}

/** Builds the same dispatch as web's text composer, with Queue as the alternate action. */
export function buildMessageCommand(input: {
  readonly threadId: ThreadId;
  readonly commandId: CommandId;
  readonly messageId: MessageId;
  readonly text: string;
  readonly running: boolean;
  readonly queue: boolean;
}): Extract<OrchestrationV2Command, { type: "message.dispatch" }> | null {
  const { threadId, commandId, messageId, running, queue } = input;
  const text = input.text.trim();
  if (!text) return null;

  const mode = resolveComposerDispatchMode({ running, alternateModifier: queue });
  return {
    type: "message.dispatch",
    commandId,
    threadId,
    messageId,
    text,
    createdBy: "user",
    creationSource: "mobile",
    attachments: [],
    ...(mode === "queue"
      ? { dispatchMode: { type: "queue_after_active" } }
      : { dispatchMode: { type: "start_immediately" }, deliveryIntent: mode }),
  };
}
