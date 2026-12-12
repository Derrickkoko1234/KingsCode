import assert from "node:assert/strict";
import { test } from "node:test";

import { getSyntaxSpans } from "./syntax.ts";

test("file extensions and fence names preserve offsets around Unicode, escapes and comments", () => {
  const text = 'const url = "猫://\\"true"; // 42\nreturn 12.5';
  for (const hint of ["src/main.TSX", "typescript"]) {
    assert.deepEqual(
      getSyntaxSpans(text, hint, true).map(({ start, end, kind }) => [
        kind,
        text.slice(start, end),
      ]),
      [
        ["keyword", "const"],
        ["string", '"猫://\\"true"'],
        ["comment", "// 42"],
        ["keyword", "return"],
        ["literal", "12.5"],
      ],
    );
  }
  assert.deepEqual(
    getSyntaxSpans("x = 3 // 2 # floor", "python").map((span) => span.kind),
    ["literal", "literal", "comment"],
  );
});

test("unknown languages, long inputs and dense token streams fall back to plain text", () => {
  assert.deepEqual(getSyntaxSpans("return 5", "notes.txt"), []);
  assert.deepEqual(getSyntaxSpans("return 5", ""), []);
  assert.deepEqual(getSyntaxSpans("const " + "x".repeat(2000), "js"), []);
  assert.deepEqual(getSyntaxSpans("const " + "x".repeat(12000), "js", true), []);
  assert.deepEqual(getSyntaxSpans("1 ".repeat(17), "json"), []);
  assert.equal(getSyntaxSpans("1 ".repeat(200), "json", true).length, 200);
  assert.deepEqual(getSyntaxSpans("1 ".repeat(201), "json", true), []);
});
