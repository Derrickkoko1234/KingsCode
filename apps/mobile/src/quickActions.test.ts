import assert from "node:assert/strict";
import { test } from "node:test";

import { resolveQuickActionHref } from "./quickActions.ts";

test("maps app icon shortcuts to existing routes", () => {
  assert.equal(resolveQuickActionHref("new-thread"), "/new-thread");
  assert.equal(resolveQuickActionHref("needs-approval"), "/(tabs)/(inbox)");
  assert.equal(resolveQuickActionHref("unknown"), undefined);
});
