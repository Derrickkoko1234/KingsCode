import { describe, expect, it } from "vitest";
import type { ChatAttachment, MessageContextRecord, MessageId, RunId } from "@t3tools/contracts";

import { planSendAllQueuedRuns, type BatchableQueuedRun } from "./queuedRunsBatch.logic";

function makeRun(
  id: string,
  text: string,
  overrides: Partial<BatchableQueuedRun> = {},
): BatchableQueuedRun {
  return {
    runId: id as RunId,
    messageId: `msg-${id}` as MessageId,
    text,
    freshContext: false,
    isGuest: false,
    attachments: [],
    contextRecords: [],
    ...overrides,
  };
}

describe("planSendAllQueuedRuns", () => {
  it("returns null when fewer than two runs are queued", () => {
    expect(planSendAllQueuedRuns([])).toBeNull();
    expect(planSendAllQueuedRuns([makeRun("r1", "First")])).toBeNull();
  });

  it("returns null when any run is guest-authored, a slash command, or a later fresh-context turn", () => {
    expect(
      planSendAllQueuedRuns([makeRun("r1", "First"), makeRun("r2", "Second", { isGuest: true })]),
    ).toBeNull();
    expect(planSendAllQueuedRuns([makeRun("r1", "First"), makeRun("r2", "/compact")])).toBeNull();
    expect(
      planSendAllQueuedRuns([
        makeRun("r1", "First"),
        makeRun("r2", "Second", { freshContext: true }),
      ]),
    ).toBeNull();
  });

  it("combines text, deduplicates attachments and context records, and lists runs to cancel", () => {
    const sharedAttachment = {
      id: "att-1",
      type: "image",
      name: "shot.png",
      mimeType: "image/png",
      sizeBytes: 120,
    } as ChatAttachment;
    const extraAttachment = {
      id: "att-2",
      type: "image",
      name: "shot2.png",
      mimeType: "image/png",
      sizeBytes: 240,
    } as ChatAttachment;
    const recordA = { contextId: "ctx-1" } as unknown as MessageContextRecord;
    const recordB = { contextId: "ctx-2" } as unknown as MessageContextRecord;

    const plan = planSendAllQueuedRuns([
      makeRun("r1", "  Fix the header alignment. ", {
        attachments: [sharedAttachment],
        contextRecords: [recordA],
      }),
      makeRun("r2", "Also update the button padding.", {
        attachments: [sharedAttachment, extraAttachment],
        contextRecords: [recordB],
      }),
      makeRun("r3", "Run unit tests afterward."),
    ]);

    expect(plan).toEqual({
      primaryRunId: "r1",
      primaryMessageId: "msg-r1",
      combinedText:
        "Fix the header alignment.\n\nAlso update the button padding.\n\nRun unit tests afterward.",
      combinedAttachments: [sharedAttachment, extraAttachment],
      combinedContextRecords: [recordA, recordB],
      cancelRunIds: ["r2", "r3"],
      count: 3,
    });
  });
});
