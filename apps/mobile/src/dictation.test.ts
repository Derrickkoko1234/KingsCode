import assert from "node:assert/strict";
import test from "node:test";
import { appendDictation, dictationError } from "./dictation.ts";

test("dictation preserves the latest typed draft and existing whitespace", () => {
  assert.equal(appendDictation("", " hello "), "hello");
  assert.equal(appendDictation("Check", "the build"), "Check the build");
  assert.equal(appendDictation("Notes:\n  ", "new line"), "Notes:\n  new line");
  assert.equal(appendDictation("Keep this", "  "), "Keep this");
});

test("dictation errors explain offline language and permission requirements", () => {
  assert.match(dictationError("network"), /offline/);
  assert.match(dictationError("not-allowed"), /microphone/);
  assert.match(dictationError("no-speech"), /No speech/);
  assert.doesNotMatch(dictationError("sensitive native error"), /sensitive/);
});
