import assert from "node:assert/strict";
import { test } from "node:test";
import {
  AuthAccessStreamError,
  AuthClientSession,
  AuthSessionId,
  type AuthClientMetadata,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";

import {
  buildClientRevocation,
  hasAuthorizedClientsWriteAccess,
  isAuthorizedClientsReadDenied,
  presentAuthorizedClient,
  sortAuthorizedClients,
} from "./authorizedClients.ts";

function makeClient(id: string, fields: Partial<AuthClientSession> = {}): AuthClientSession {
  return {
    sessionId: AuthSessionId.make(id),
    subject: "client",
    scopes: ["access:read", "access:write"],
    method: "bearer-access-token",
    client: { deviceType: "unknown" },
    issuedAt: DateTime.makeUnsafe("2026-12-01T00:00:00Z"),
    expiresAt: DateTime.makeUnsafe("2027-12-01T00:00:00Z"),
    lastConnectedAt: null,
    current: false,
    connected: false,
    ...fields,
  };
}

test("sorts the current device first, then connected devices, then by when they were created", () => {
  const newOffline = makeClient("new-offline", {
    issuedAt: DateTime.makeUnsafe("2026-12-11T00:00:00Z"),
  });
  const oldOnline = makeClient("old-online", { connected: true });
  const current = makeClient("current", { current: true });
  const oldOffline = makeClient("old-offline");
  const clients = [oldOffline, newOffline, oldOnline, current];
  assert.deepEqual(sortAuthorizedClients(clients), [current, oldOnline, newOffline, oldOffline]);
  assert.equal(clients[0], oldOffline);
});

test("presents device metadata and only uses this phone's platform for the current session", () => {
  const cases = [
    [{ deviceType: "unknown" }, "Browser", "globe"],
    [{ deviceType: "unknown", os: "iOS" }, "Browser", "globe"],
    [{ deviceType: "desktop" }, "Desktop", "desktopcomputer"],
    [{ deviceType: "mobile", surface: "mobile-web", os: "iOS" }, "Mobile web", "globe"],
    [{ deviceType: "mobile", surface: "mobile-app" }, "Mobile app", "iphone"],
    [{ deviceType: "mobile", surface: "mobile-app", os: "Android" }, "Android", "iphone"],
    [{ deviceType: "ios", surface: "mobile-app" }, "iOS", "iphone"],
    [{ deviceType: "android" }, "Android", "iphone"],
  ] as const satisfies readonly [AuthClientMetadata, string, string][];
  for (const [client, surfaceLabel, icon] of cases) {
    assert.deepEqual(presentAuthorizedClient(makeClient("other", { client }), "ios"), {
      name: surfaceLabel,
      surfaceLabel,
      icon,
    });
  }
  assert.deepEqual(
    presentAuthorizedClient(
      makeClient("current", {
        current: true,
        client: { label: "My phone", deviceType: "mobile", surface: "mobile-app" },
      }),
      "android",
    ),
    { name: "My phone", surfaceLabel: "Android", icon: "iphone" },
  );
});

test("uses actual grants from the current session to enable revoking other clients", () => {
  const other = makeClient("other");
  assert.equal(hasAuthorizedClientsWriteAccess([other]), false);
  assert.equal(
    hasAuthorizedClientsWriteAccess([other, makeClient("current", { current: true })]),
    true,
  );
  assert.equal(
    hasAuthorizedClientsWriteAccess([
      other,
      makeClient("current", { current: true, permissions: ["access:read"] }),
    ]),
    false,
  );
  assert.equal(
    isAuthorizedClientsReadDenied(
      new AuthAccessStreamError({ message: "This client lacks the access:read permission" }),
    ),
    true,
  );
  assert.equal(isAuthorizedClientsReadDenied(new Error("Disconnected")), false);
});

test("selects logout for this device, client-ID revocation for others, or bulk revocation", () => {
  const current = makeClient("current", { current: true });
  const other = makeClient("other", { connected: true });
  assert.deepEqual(buildClientRevocation(current), { kind: "current" });
  assert.deepEqual(buildClientRevocation(other), {
    kind: "single",
    input: { sessionId: other.sessionId },
  });
  assert.deepEqual(buildClientRevocation(null), { kind: "others" });
});
