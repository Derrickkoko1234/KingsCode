import assert from "node:assert/strict";
import { test } from "node:test";

import {
  diffPushRegistrations,
  needsPushSystemSettings,
  shouldOfferPushAlerts,
} from "./pushAlerts.ts";
import { resolvePushNotificationRoute } from "./routes.ts";

const environmentId = "11111111-1111-4111-8111-111111111111";
const threadId = "abcdefab-cdef-4abc-8abc-abcdefabcdef";
const pushLink = `kingscode://thread/${environmentId}/${threadId}`;

test("routes canonical push links to their thread or Inbox", () => {
  assert.deepEqual(resolvePushNotificationRoute(pushLink, [{ id: environmentId }]), {
    pathname: "/thread/[environmentId]/[threadId]",
    params: { environmentId, threadId },
  });
  assert.equal(resolvePushNotificationRoute(pushLink, []), "/(tabs)/(inbox)");
  assert.equal(resolvePushNotificationRoute("kingscode:///", []), "/(tabs)/(inbox)");
});

test("rejects alternate push link spellings and unrelated routes", () => {
  const malformed = [
    undefined,
    null,
    { deepLink: pushLink },
    "kingscode://",
    "kingscode:////",
    "kingscode://pair#token=test",
    `https://thread/${environmentId}/${threadId}`,
    `kingscode:///thread/${environmentId}/${threadId}`,
    `kingscode://thread:123/${environmentId}/${threadId}`,
    `kingscode://other@thread/${environmentId}/${threadId}`,
    `kingscode://thread/${environmentId}/invalid`,
    `${pushLink}/`,
    `${pushLink}?`,
    `${pushLink}#`,
    `${pushLink}\n`,
    ` ${pushLink}`,
    pushLink.replace(threadId, threadId.toUpperCase()),
    pushLink.replace(threadId, `%61${threadId.slice(1)}`),
  ];
  for (const link of malformed) {
    assert.equal(resolvePushNotificationRoute(link, [{ id: environmentId }]), null, String(link));
  }
});

test("registers on launch, adds new pairings, and replaces rotated tokens", () => {
  const first = { id: "first" };
  const second = { id: "second" };
  const token = { platform: "apns", token: "old" } as const;
  const rotated = { ...token, token: "new" };
  const confirmed = new WeakMap([[first, token]]);

  assert.deepEqual(diffPushRegistrations([first, second], token, new WeakMap()), [first, second]);
  assert.deepEqual(diffPushRegistrations([first, second], { ...token }, confirmed), [second]);
  assert.deepEqual(diffPushRegistrations([first, second], rotated, confirmed), [first, second]);
  const repaired = { ...first };
  assert.deepEqual(diffPushRegistrations([repaired], token, confirmed), [repaired]);
});

test("retries unconfirmed deletes and waits while a token is unavailable", () => {
  const first = { id: "first" };
  const second = { id: "second" };
  const third = { id: "third" };
  const confirmed = new WeakMap([
    [first, { platform: "fcm", token: "token" } as const],
    [second, null],
  ]);
  assert.deepEqual(diffPushRegistrations([first, second, third], null, confirmed), [first, third]);
  assert.deepEqual(diffPushRegistrations([first, second], undefined, confirmed), []);
});

test("offers the permission pre-prompt only after the first successful pairing", () => {
  assert.equal(shouldOfferPushAlerts(false, false, null), false);
  assert.equal(shouldOfferPushAlerts(true, true, null), false);
  assert.equal(shouldOfferPushAlerts(true, false, undefined), false);
  assert.equal(shouldOfferPushAlerts(true, false, "skipped"), false);
  assert.equal(shouldOfferPushAlerts(true, false, "disabled"), false);
  assert.equal(shouldOfferPushAlerts(true, false, "enabled"), false);
  assert.equal(shouldOfferPushAlerts(true, false, null), true);
});

test("respects denial and still lets Android show its first permission prompt", () => {
  const denied = { denied: true, canAskAgain: true };
  assert.equal(needsPushSystemSettings(denied, null, false), true);
  assert.equal(needsPushSystemSettings(denied, null, true), false);
  assert.equal(needsPushSystemSettings(denied, "skipped", true), false);
  assert.equal(needsPushSystemSettings(denied, "enabled", true), true);
  assert.equal(needsPushSystemSettings(denied, "disabled", true), true);
  assert.equal(needsPushSystemSettings({ ...denied, canAskAgain: false }, null, true), true);
  assert.equal(needsPushSystemSettings({ ...denied, denied: false }, null, false), false);
});
