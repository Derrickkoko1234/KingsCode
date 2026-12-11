import assert from "node:assert/strict";
import { test } from "node:test";
import { CommandId, ProviderInstanceId, ThreadId, type ModelSelection } from "@t3tools/contracts";

import { buildThreadModelSelectionCommand } from "./threadModelSelection.ts";

const ids = {
  threadId: ThreadId.make("thread"),
  commandId: CommandId.make("change-model"),
};
const currentSelection: ModelSelection = {
  instanceId: ProviderInstanceId.make("codex"),
  model: "gpt-6",
};

test("saves a different model on the same provider instance", () => {
  const nextSelection = { ...currentSelection, model: "gpt-6-mini" };
  assert.deepEqual(buildThreadModelSelectionCommand({ ...ids, currentSelection, nextSelection }), {
    ...ids,
    type: "thread.model-selection.set",
    modelSelection: nextSelection,
  });
});

test("saves an effort-only change with the full selection", () => {
  const nextSelection: ModelSelection = {
    ...currentSelection,
    options: [
      { id: "reasoningEffort", value: "high" },
      { id: "fast", value: true },
    ],
  };
  assert.deepEqual(buildThreadModelSelectionCommand({ ...ids, currentSelection, nextSelection }), {
    ...ids,
    type: "thread.model-selection.set",
    modelSelection: nextSelection,
  });
});

test("defers another provider instance even when it offers the same model", () => {
  const nextSelection = { ...currentSelection, instanceId: ProviderInstanceId.make("codex-work") };
  assert.equal(buildThreadModelSelectionCommand({ ...ids, currentSelection, nextSelection }), null);
});
