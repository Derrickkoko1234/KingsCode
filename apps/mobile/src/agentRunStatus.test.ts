import assert from "node:assert/strict";
import { test } from "node:test";
import { RuntimeRequestId } from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";
import { agentRunEvent } from "./agentRunStatus.ts";

test("maps requests and resumed runs to Live Activity updates", () => {
  const thread = { status: "running", pendingRuntimeRequest: null } as const;
  const request = { id: RuntimeRequestId.make("request"), createdAt: makeUnsafe(0) };
  for (const pendingRuntimeRequest of [
    { ...request, kind: "permission" },
    { ...request, kind: "user_input", blocking: false },
    { ...request, kind: "user_input", userOnly: true },
    { ...request, kind: "mcp-elicitation" },
  ] as const) {
    assert.deepEqual(agentRunEvent({ ...thread, pendingRuntimeRequest }), {
      event: "update",
      status: "needs_action",
    });
  }
  assert.deepEqual(agentRunEvent(thread), { event: "update", status: "running" });
  assert.deepEqual(
    agentRunEvent({ ...thread, status: "completed", activityRunStatus: "starting" }),
    {
      event: "update",
      status: "running",
    },
  );
});

test("ends Live Activities for terminal runs and ignores idle or queued threads", () => {
  const event = (status: Parameters<typeof agentRunEvent>[0]["status"]) =>
    agentRunEvent({ status, pendingRuntimeRequest: null });
  assert.deepEqual(event("completed"), { event: "end", status: "completed" });
  for (const status of ["failed", "interrupted"] as const) {
    assert.deepEqual(event(status), { event: "end", status: "failed" });
  }
  assert.equal(event("idle"), undefined);
  assert.equal(event("queued"), undefined);
});
