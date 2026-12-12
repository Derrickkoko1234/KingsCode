import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CommandId,
  MessageId,
  ProviderInstanceId,
  ThreadId,
  type ChatImageAttachment,
} from "@t3tools/contracts";
import {
  ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
  toKindScopedComposerContextId,
} from "@t3tools/shared/composerContextReferences";

import { buildMessageCommand, isActiveRun } from "./threadComposer.ts";

const ids = {
  threadId: ThreadId.make("thread"),
  commandId: CommandId.make("command"),
  messageId: MessageId.make("message"),
};

test("sends a plain message and preserves its line breaks", () => {
  assert.deepEqual(
    buildMessageCommand({
      ...ids,
      text: "  First line\nSecond line  ",
      running: false,
      queue: false,
    }),
    {
      ...ids,
      type: "message.dispatch",
      text: "First line\nSecond line",
      createdBy: "user",
      creationSource: "mobile",
      attachments: [],
      dispatchMode: { type: "start_immediately" },
      deliveryIntent: "auto",
    },
  );
  assert.equal(buildMessageCommand({ ...ids, text: " \n ", running: false, queue: false }), null);
});

test("defaults to steering an active run and only queues on the alternate action", () => {
  const input = { ...ids, text: "Follow-up", running: true };
  const steer = buildMessageCommand({ ...input, queue: false });
  assert.deepEqual(steer?.dispatchMode, { type: "start_immediately" });
  assert.equal(steer?.deliveryIntent, "steer");
  const queue = buildMessageCommand({ ...input, queue: true });
  assert.deepEqual(queue?.dispatchMode, { type: "queue_after_active" });
  assert.equal(Object.hasOwn(queue ?? {}, "deliveryIntent"), false);
  assert.equal(
    buildMessageCommand({ ...input, running: false, queue: true })?.deliveryIntent,
    "auto",
  );
});

test("starting, preparing and waiting runs support active actions, queued runs do not", () => {
  for (const status of ["running", "starting", "preparing", "waiting"] as const) {
    assert.equal(isActiveRun(status), true, status);
  }
  for (const status of ["idle", "queued", "completed", "interrupted", "failed"] as const) {
    assert.equal(isActiveRun(status), false, status);
  }
});

test("queues an attachment-only message with the upload id and selected model options", () => {
  const image: ChatImageAttachment = {
    type: "image",
    id: "uploaded-image",
    name: "photo.jpg",
    mimeType: "image/jpeg",
    sizeBytes: 100,
  };
  const modelSelection = {
    instanceId: ProviderInstanceId.make("codex"),
    model: "gpt-6",
    options: [{ id: "reasoningEffort", value: "high" }],
  };
  const command = buildMessageCommand({
    ...ids,
    text: " ",
    attachments: [image],
    modelSelection,
    running: true,
    queue: true,
  });
  assert.equal(command?.text, ATTACHMENT_ONLY_BOOTSTRAP_PROMPT);
  assert.deepEqual(command?.attachments, [image]);
  assert.deepEqual(command?.modelSelection, modelSelection);
  assert.deepEqual(command?.dispatchMode, { type: "queue_after_active" });
  assert.deepEqual(command?.context?.records[0], {
    version: 1,
    kind: "image",
    contextId: toKindScopedComposerContextId("image", image.id),
    label: image.name,
    attachmentId: image.id,
    name: image.name,
    mimeType: image.mimeType,
    sizeBytes: image.sizeBytes,
  });
});
