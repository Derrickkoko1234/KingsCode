import assert from "node:assert/strict";
import { test } from "node:test";

import {
  encodeTerminalControl,
  encodeTerminalOutput,
  encodeTerminalShortcut,
  parseHiddenShortcuts,
  parseTerminalMessage,
} from "./terminalBridge.ts";

test("terminal shortcuts encode control keys and both cursor modes", () => {
  assert.equal(encodeTerminalShortcut("Escape", false, false), "\x1b");
  assert.equal(encodeTerminalShortcut("Tab", false, false), "\t");
  assert.equal(encodeTerminalShortcut("Interrupt", false, false), "\x03");
  assert.equal(encodeTerminalShortcut("ArrowLeft", false, false), "\x1b[D");
  assert.equal(encodeTerminalShortcut("ArrowDown", false, true), "\x1bOB");
  assert.equal(encodeTerminalShortcut("ArrowUp", true, true), "\x1b[1;5A");
  assert.equal(encodeTerminalShortcut("ArrowRight", false, false), "\x1b[C");
});

test("sticky Control maps ASCII and preserves paste and composed input", () => {
  assert.equal(encodeTerminalControl("a"), "\x01");
  assert.equal(encodeTerminalControl("Z"), "\x1a");
  assert.equal(encodeTerminalControl("["), "\x1b");
  assert.equal(encodeTerminalControl(" "), "\x00");
  assert.equal(encodeTerminalControl("?"), "\x7f");
  assert.equal(encodeTerminalControl("echo 猫"), "echo 猫");
  assert.equal(encodeTerminalControl("é"), "é");
});

test("output chunks round-trip UTF-8 and binary without exceeding the bridge limit", () => {
  const text = "a".repeat(32 * 1024 - 1) + "🙂\x1b[0m\x00終";
  const chunks = Array.from(encodeTerminalOutput(text), (chunk) => Buffer.from(chunk, "base64"));
  assert.equal(chunks.length, 2);
  assert.equal(chunks[0]?.length, 32 * 1024);
  assert.equal(Buffer.concat(chunks).toString("utf8"), text);
  const bytes = Uint8Array.of(0, 1, 27, 128, 255);
  assert.deepEqual(
    Buffer.from([...encodeTerminalOutput(bytes)].join(""), "base64"),
    Buffer.from(bytes),
  );
  assert.deepEqual([...encodeTerminalOutput("")], []);
});

test("the bridge rejects invalid input, shortcut names and dimensions", () => {
  assert.deepEqual(parseTerminalMessage('{"type":"resize","cols":80,"rows":24}'), {
    type: "resize",
    cols: 80,
    rows: 24,
  });
  assert.deepEqual(parseTerminalMessage('{"type":"input","data":"猫","binary":false}'), {
    type: "input",
    data: "猫",
    binary: false,
  });
  assert.equal(parseTerminalMessage('{"type":"input","data":"猫","binary":true}'), null);
  assert.equal(parseTerminalMessage('{"type":"resize","cols":0,"rows":24}'), null);
  assert.equal(parseTerminalMessage('{"type":"resize","cols":80,"rows":501}'), null);
  assert.equal(
    parseTerminalMessage('{"type":"shortcut","key":"constructor","applicationCursorKeys":false}'),
    null,
  );
  assert.equal(parseTerminalMessage('{"type":"close"}'), null);
  assert.equal(parseTerminalMessage("{"), null);
  assert.equal(
    parseTerminalMessage(
      JSON.stringify({ type: "input", data: "a".repeat(128 * 1024 + 1), binary: false }),
    ),
    null,
  );
});

test("hidden shortcuts round trip without accepting unknown keys or changing bridge validation", () => {
  const hidden = ["Control", "ArrowLeft", "Interrupt"];
  assert.deepEqual(parseHiddenShortcuts(JSON.stringify(hidden)), hidden);
  assert.deepEqual(parseHiddenShortcuts('[false,"Tab","toString","Other"]'), ["Tab"]);
  for (const value of [null, "{", "{}", "false"]) assert.deepEqual(parseHiddenShortcuts(value), []);
  assert.equal(
    parseTerminalMessage(
      JSON.stringify({ type: "shortcut", key: "Control", applicationCursorKeys: false }),
    ),
    null,
  );
});
