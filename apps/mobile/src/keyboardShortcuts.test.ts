import assert from "node:assert/strict";
import { test } from "node:test";

import { runComposerShortcut, textInputShortcut } from "./keyboardShortcuts.ts";

test("Escape dismisses the active input overlay", () => {
  assert.equal(textInputShortcut("Escape"), "dismiss");
});

test("ordinary input, including Return, never triggers a shortcut", () => {
  for (const key of ["Enter", "Tab", "ArrowUp", "ArrowDown", "n", "k", "f", "[", "]"]) {
    assert.equal(textInputShortcut(key), undefined);
  }
});

test("hardware commands invoke exactly the matching composer action", () => {
  const calls: string[] = [];
  const actions = {
    send: () => calls.push("send"),
    queue: () => calls.push("queue"),
    newThread: () => calls.push("newThread"),
    dismiss: () => calls.push("dismiss"),
  };
  for (const command of ["send", "queue", "newThread", "dismiss"]) {
    runComposerShortcut(command, actions);
  }
  assert.deepEqual(calls, ["send", "queue", "newThread", "dismiss"]);
});

test("unavailable commands and unrecognized native events never send a draft", () => {
  const send = () => assert.fail("unexpected send");
  runComposerShortcut("queue", { send });
  runComposerShortcut("newThread", { send });
  runComposerShortcut("Enter", { send });
  runComposerShortcut("send", {});
  runComposerShortcut("constructor", { send });
});
