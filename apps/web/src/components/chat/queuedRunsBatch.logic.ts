/**
 * Pure planning helpers for combining multiple queued follow-up runs into a
 * single combined message ("Send all").
 */

import {
  isAttachmentOnlyBootstrapPrompt,
  restoreAttachmentOnlyBootstrapPrompt,
} from "@t3tools/shared/composerContextReferences";
import { isSlashCommand } from "@t3tools/shared/composerTrigger";
import type { ChatAttachment, MessageContextRecord, MessageId, RunId } from "@t3tools/contracts";

export interface BatchableQueuedRun {
  readonly runId: RunId;
  readonly messageId: MessageId;
  readonly text: string;
  readonly freshContext: boolean;
  readonly isGuest: boolean;
  readonly attachments: ReadonlyArray<ChatAttachment>;
  readonly contextRecords: ReadonlyArray<MessageContextRecord>;
}

export interface SendAllQueuedPlan {
  readonly primaryRunId: RunId;
  readonly primaryMessageId: MessageId;
  readonly combinedText: string;
  readonly combinedAttachments: ReadonlyArray<ChatAttachment>;
  readonly combinedContextRecords: ReadonlyArray<MessageContextRecord>;
  readonly cancelRunIds: ReadonlyArray<RunId>;
  readonly count: number;
}

/**
 * Plans how to combine 2+ queued follow-up runs into a single edit-then-dispatch
 * action. Returns `null` when fewer than 2 runs are queued, or when any run is
 * guest-authored, a slash command, or starts a fresh context (after the first).
 */
export function planSendAllQueuedRuns(
  runs: ReadonlyArray<BatchableQueuedRun>,
): SendAllQueuedPlan | null {
  if (runs.length < 2) return null;

  for (let index = 0; index < runs.length; index += 1) {
    const run = runs[index]!;
    if (run.isGuest) return null;
    if (index > 0 && run.freshContext) return null;
    if (isSlashCommand({ text: run.text, attachments: run.attachments })) return null;
  }

  const primary = runs[0]!;
  const textParts: Array<string> = [];
  const attachmentsById = new Map<string, ChatAttachment>();
  const contextRecordsById = new Map<string, MessageContextRecord>();

  for (const run of runs) {
    if (!isAttachmentOnlyBootstrapPrompt(run.text)) {
      const trimmed = run.text.trim();
      if (trimmed.length > 0) {
        textParts.push(trimmed);
      }
    }
    for (const attachment of run.attachments) {
      if (!attachmentsById.has(attachment.id)) {
        attachmentsById.set(attachment.id, attachment);
      }
    }
    for (const record of run.contextRecords) {
      contextRecordsById.set(record.contextId, record);
    }
  }

  const combinedAttachments = Array.from(attachmentsById.values());
  const combinedText = restoreAttachmentOnlyBootstrapPrompt(
    textParts.join("\n\n"),
    combinedAttachments.length > 0,
  );

  return {
    primaryRunId: primary.runId,
    primaryMessageId: primary.messageId,
    combinedText,
    combinedAttachments,
    combinedContextRecords: Array.from(contextRecordsById.values()),
    cancelRunIds: runs.slice(1).map((run) => run.runId),
    count: runs.length,
  };
}
