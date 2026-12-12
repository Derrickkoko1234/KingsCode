import assert from "node:assert/strict";
import { test } from "node:test";
import { createAndroidRunFactory } from "./androidRunNotifications.ts";

test("Android restores the same notification ID and keeps its URL local", async () => {
  const id = "ab".repeat(16);
  const url = "kingscode://thread/environment/thread";
  const updates: string[] = [];
  const factory = createAndroidRunFactory({
    start(link, startedAtSeconds) {
      assert.equal(link, url);
      return startedAtSeconds === 11 ? id : null;
    },
    activeIds: () => [id],
    async update(runId, status) {
      assert.equal(runId, id);
      updates.push(status);
    },
  });
  assert.equal(factory.start({ status: "running", startedAt: 10 }, url), null);
  const activity = factory.start({ status: "running", startedAt: 11 }, url);
  assert.equal(await activity?.getPushToken(), `fcm:${id}`);
  const [restored] = factory.getInstances();
  assert.equal(restored.getId(), activity?.getId());
  assert.equal(await restored.getPushToken(), `fcm:${id}`);
  await restored.update({ status: "needs_action", startedAt: 11 });
  await restored.end("default", { status: "completed", startedAt: 11 });
  await restored.end("immediate", { status: "failed", startedAt: 11 });
  assert.deepEqual(updates, ["needs_action", "completed", "dismiss"]);
});
