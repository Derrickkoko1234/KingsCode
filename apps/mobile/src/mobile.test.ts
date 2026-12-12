/// <reference types="node" />

import assert from "node:assert/strict";
import { test } from "node:test";
import { buildMobilePairingLink, buildPairingAppLink } from "@t3tools/shared/remote";

import {
  getConnectionAvailability,
  getRetryDelayMs,
  getRoutesAfterDisconnect,
} from "./reconnect.ts";
import {
  classifyRouteError,
  isPairingLink,
  requireAllowedRoute,
  resolveMobilePairingTarget,
  tryRoutes,
  type RouteDiagnostic,
} from "./routes.ts";
import {
  deserializeEnvironments,
  getCredentialKey,
  serializeEnvironments,
} from "./savedEnvironments.ts";

const primary = "https://machine.example.com";
const lan = "http://192.168.1.8:3773";
const publicHttp = "http://8.8.8.8:3773";
const vpn = "https://machine.example.ts.net";

test("resolves HTTPS, wrapped and native fragment links in route order", () => {
  const fragment = new URLSearchParams([
    ["token", "code+1"],
    ["route", lan],
    ["route", vpn],
    ["route", lan],
    ["route", "https://user:password@other.example.com"],
  ]);
  const link = `${primary}/pair#${fragment}`;
  assert.equal(isPairingLink(link), true);
  assert.equal(isPairingLink(buildPairingAppLink(link)), true);
  assert.equal(
    isPairingLink(buildPairingAppLink(link).replace("kingscode:", "t3code-beta:")),
    true,
  );
  assert.equal(isPairingLink(`${primary}/other#${fragment}`), false);
  const expected = { credential: "code+1", routes: [primary, lan, vpn] };
  assert.deepEqual(resolveMobilePairingTarget({ pairingUrl: link }), expected);
  assert.deepEqual(resolveMobilePairingTarget({ pairingUrl: buildPairingAppLink(link) }), expected);
  assert.deepEqual(
    resolveMobilePairingTarget({
      pairingUrl: `kingscode://pair#token=code%2B1&route=${primary}&route=${lan}&route=${vpn}`,
    }),
    expected,
  );
  assert.deepEqual(
    resolveMobilePairingTarget({ host: "machine.example.com", pairingCode: "  abc  " }),
    {
      credential: "abc",
      routes: [primary],
    },
  );
});

test("verified links keep the entire pairing request in the fragment", () => {
  const link = buildMobilePairingLink(`${primary}/pair#token=code%2B1&route=${lan}`);
  assert.equal(link.split("#")[0], "https://kingscode.dev/pair");
  assert.ok(isPairingLink(link));
  assert.deepEqual(resolveMobilePairingTarget({ pairingUrl: link }), {
    credential: "code+1",
    routes: [primary, lan],
  });
  for (const pairingUrl of [
    "https://kingscode.dev/pair#token=code",
    "https://kingscode.dev/pair?pairingUrl=bad",
    buildMobilePairingLink(`${primary}/other#token=code`),
  ]) {
    assert.throws(() => resolveMobilePairingTarget({ pairingUrl }));
  }
});

test("retains refused origins for diagnostics and falls back without handing them a request", async () => {
  const { routes } = resolveMobilePairingTarget({
    pairingUrl: `${publicHttp}/pair#token=code&route=${primary}&route=${lan}&route=${vpn}`,
  });
  assert.deepEqual(routes, [publicHttp, primary, lan, vpn]);
  const visited: string[] = [];
  const diagnostics: RouteDiagnostic[] = [];
  const result = await tryRoutes(
    routes,
    async (url) => {
      visited.push(url.origin);
      if (url.origin === primary) throw new Error("Network error");
      return url.origin;
    },
    (diagnostic) => diagnostics.push(diagnostic),
  );
  assert.equal(result, lan);
  assert.deepEqual(visited, [primary, lan]);
  assert.deepEqual(
    diagnostics.map(({ result }) => result),
    ["refused plain HTTP", "unreachable", "connected"],
  );
  assert.match(diagnostics[0]?.lastError ?? "", /Use HTTPS/);
  assert.equal(diagnostics[0]?.latencyMs, undefined);
  assert.equal(typeof diagnostics[2]?.latencyMs, "number");
  assert.throws(
    () => requireAllowedRoute("http://192.168.1.8@outside.example"),
    /HTTP or HTTPS origin/,
  );
  assert.throws(() => requireAllowedRoute("http://outside.example"), /Use HTTPS/);
  assert.equal(requireAllowedRoute("http://[fd00::1]:3773").hostname, "[fd00::1]");
  assert.equal(requireAllowedRoute("http://machine.local:3773").hostname, "machine.local");
});

test("does not keep trying routes after a foreground connection cycle is cancelled", async () => {
  const controller = new AbortController();
  const visited: string[] = [];
  const diagnostics: RouteDiagnostic[] = [];
  await assert.rejects(
    tryRoutes(
      [primary, lan],
      async (url) => {
        visited.push(url.origin);
        controller.abort();
        throw new Error("Connection closed.");
      },
      (diagnostic) => diagnostics.push(diagnostic),
      controller.signal,
    ),
    { name: "AbortError" },
  );
  assert.deepEqual(visited, [primary]);
  assert.deepEqual(diagnostics, []);
});

test("stores only metadata and guards persisted route shape", () => {
  const environment = {
    id: "example",
    label: "Workstation",
    routes: [primary, lan],
    credential: "secret",
  };
  const serialized = serializeEnvironments([environment]);
  assert.equal(serialized.includes(environment.credential), false);
  assert.deepEqual(deserializeEnvironments(serialized), [
    { id: environment.id, label: environment.label, routes: [primary, lan] },
  ]);
  assert.deepEqual(deserializeEnvironments(null), []);
  assert.throws(
    () => deserializeEnvironments('[{"id":"x","label":"X","routes":["https://host/?token=leak"]}]'),
    /invalid route/,
  );
  assert.throws(
    () => deserializeEnvironments(serializeEnvironments([environment, environment])),
    /duplicate/,
  );
  assert.match(getCredentialKey("a/b.🚀"), /^[a-zA-Z0-9._-]+$/);
  assert.notEqual(getCredentialKey("a/b"), getCredentialKey("a.2Fb"));
});

test("waits for foreground and network and caps retry delays", () => {
  assert.equal(getConnectionAvailability(false, true), "paused");
  assert.equal(getConnectionAvailability(true, false), "offline");
  assert.equal(getConnectionAvailability(true, undefined), "ready");
  assert.equal(getRetryDelayMs(0, true), 1_000);
  assert.equal(getRetryDelayMs(1, true), 2_000);
  assert.equal(getRetryDelayMs(10, true), 30_000);
  assert.equal(getRetryDelayMs(0, false), null);
  assert.deepEqual(getRoutesAfterDisconnect([primary, lan, vpn], primary), [lan, vpn, primary]);
  assert.deepEqual(getRoutesAfterDisconnect([primary, lan, vpn], lan), [primary, vpn, lan]);
});

test("classifies HTTP and WebSocket failures without leaking a request error body", () => {
  const error = new Error("Daemon authentication failed: secret-token");
  error.name = "DaemonAuthError";
  for (const rejected of [
    error,
    { _tag: "EnvironmentAuthInvalidError" },
    { status: 401 },
    { status: 403 },
  ]) {
    assert.equal(classifyRouteError(primary, rejected, 27).result, "auth rejected");
  }
  const classified = classifyRouteError(primary, error, 27);
  assert.equal(classified.latencyMs, 27);
  assert.equal(classified.lastError?.includes("secret-token"), false);
  assert.equal(
    classifyRouteError(primary, { _tag: "RemoteEnvironmentAuthTimeoutError" }).result,
    "timeout",
  );
  assert.equal(
    classifyRouteError(primary, new Error("Timed out authenticating with KingsCode daemon")).result,
    "timeout",
  );
  assert.equal(classifyRouteError(primary, { status: 502 }).result, "unreachable");
  const forbidden = Object.assign(new Error("Missing scope"), { code: "forbidden" });
  assert.equal(classifyRouteError(primary, forbidden).result, "auth rejected");
  const scopeRejected = classifyRouteError(primary, {
    _tag: "EnvironmentRequestInvalidError",
    reason: "scope_not_granted",
  });
  assert.equal(scopeRejected.result, "auth rejected");
  assert.match(scopeRejected.lastError ?? "", /does not grant project access/);
});

test("supplies missing base64 globals with browser byte-string behavior", async () => {
  const { atob, btoa } = globalThis;
  Reflect.deleteProperty(globalThis, "atob");
  Reflect.deleteProperty(globalThis, "btoa");
  try {
    await import("./nativeBase64.ts");
    const bytes = "\u0000\u00ff\u0080";
    const encoded = btoa(bytes);
    assert.equal(globalThis.btoa(bytes), encoded);
    assert.equal(globalThis.atob(encoded), bytes);
    assert.equal(globalThis.atob(" YQ "), "a");
    assert.throws(() => globalThis.btoa("✓"), { name: "InvalidCharacterError" });
    assert.throws(() => globalThis.atob("invalid!"), { name: "InvalidCharacterError" });
  } finally {
    Object.assign(globalThis, { atob, btoa });
  }
});
