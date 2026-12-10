import assert from "node:assert/strict";
import { test } from "node:test";
import { CommandId, MessageId, ThreadId } from "@t3tools/contracts";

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
