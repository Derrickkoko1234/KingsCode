import { attachmentContextRecord } from "@t3tools/client-runtime/state/attachments";
import { resolveComposerDispatchMode } from "@t3tools/client-runtime/state/composer-dispatch";
import { ATTACHMENT_ONLY_BOOTSTRAP_PROMPT } from "@t3tools/shared/composerContextReferences";
import type {
  ChatFileAttachment,
  ChatImageAttachment,
  CommandId,
  MessageId,
  ModelSelection,
  OrchestrationMessageContext,
  OrchestrationV2Command,
  OrchestrationV2ThreadShell,
  ThreadId,
} from "@t3tools/contracts";

export type ComposerMessageAttachment = ChatImageAttachment | ChatFileAttachment;

/** Binds attachments to their stored ids using the same context records as web. */
export function composerAttachmentContext(
  attachments: readonly ComposerMessageAttachment[],
): OrchestrationMessageContext | undefined {
  if (attachments.length === 0) return undefined;
  return {
    version: 1,
    records: attachments.map((attachment) =>
      attachmentContextRecord({ attachment, attachmentId: attachment.id }),
    ),
  };
}

/** Keeps stop and follow-up actions available while a run waits for the user or provider. */
export function isActiveRun(status: OrchestrationV2ThreadShell["status"]) {
  return (
    status === "running" || status === "waiting" || status === "starting" || status === "preparing"
  );
}

/** Builds web's dispatch with uploaded attachment records and the next turn's model options. */
export function buildMessageCommand(input: {
  readonly threadId: ThreadId;
  readonly commandId: CommandId;
  readonly messageId: MessageId;
  readonly text: string;
  readonly attachments?: readonly ComposerMessageAttachment[];
  readonly modelSelection?: ModelSelection;
  readonly running: boolean;
  readonly queue: boolean;
}): Extract<OrchestrationV2Command, { type: "message.dispatch" }> | null {
  const {
    threadId,
    commandId,
    messageId,
    running,
    queue,
    attachments = [],
    modelSelection,
  } = input;
  const text = input.text.trim();
  if (!text && attachments.length === 0) return null;

  const mode = resolveComposerDispatchMode({ running, alternateModifier: queue });
  const context = composerAttachmentContext(attachments);
  return {
    type: "message.dispatch",
    commandId,
    threadId,
    messageId,
    text: text || ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
    createdBy: "user",
    creationSource: "mobile",
    attachments,
    ...(context === undefined ? {} : { context }),
    ...(modelSelection === undefined ? {} : { modelSelection }),
    ...(mode === "queue"
      ? { dispatchMode: { type: "queue_after_active" } }
      : { dispatchMode: { type: "start_immediately" }, deliveryIntent: mode }),
  };
}
