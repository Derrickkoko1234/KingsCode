import assert from "node:assert/strict";
import { test } from "node:test";

import { textInputShortcut } from "./keyboardShortcuts.ts";

test("Escape dismisses the active input overlay", () => {
  assert.equal(textInputShortcut("Escape"), "dismiss");
});

test("ordinary input, including Return, never triggers a shortcut", () => {
  for (const key of ["Enter", "Tab", "ArrowUp", "ArrowDown", "n", "k", "f", "[", "]"]) {
    assert.equal(textInputShortcut(key), undefined);
  }
});
