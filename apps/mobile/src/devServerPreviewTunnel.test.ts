// Covers the native relay's path checks, loopback navigation scope, and cleanup.
import assert from "node:assert/strict";
import { test } from "node:test";

import { getDisplayedPreviewPath, isPreviewNavigationAllowed } from "./devServerPreview.ts";
import {
  createLoopbackPreviewProxy,
  isPreviewTunnelPath,
  openNativePreviewRelay,
  type NativePreviewRelay,
} from "./devServerPreviewTunnel.ts";

const tunnelPath = "/api/preview-tunnel/test-tunnel";

function createRelay(open: () => Promise<number>) {
  const opened: string[][] = [];
  const closed: number[] = [];
  const relay: NativePreviewRelay = {
    async open(...args) {
      opened.push(args);
      return open();
    },
    async close(localPort) {
      closed.push(localPort);
    },
  };
  return { relay, opened, closed };
}

function input(signal = new AbortController().signal) {
  return {
    httpBaseUrl: "https://machine.example:8443",
    bearerToken: "test-bearer",
    tunnelPath,
    signal,
  };
}

test("accepts only a single daemon tunnel path", () => {
  assert.equal(isPreviewTunnelPath(tunnelPath), true);
  for (const path of [
    "/api/preview-tunnel/",
    "/api/preview-tunnel/test-tunnel/",
    "/api/preview-tunnel/test-tunnel\n",
    "/api/preview-tunnel/../test-tunnel",
    "/api/preview-tunnel/%2e%2e",
    "/api/preview-tunnel/test-tunnel?query",
    "/api/preview-tunnel/test-tunnel#fragment",
    "/api/preview-tunnel/test tunnel",
    "/api/preview-proxy/test-tunnel/",
    "//elsewhere.example/api/preview-tunnel/test-tunnel",
  ]) {
    assert.equal(isPreviewTunnelPath(path), false, path);
  }
});

test("serves the relay from the loopback root only", () => {
  const proxy = createLoopbackPreviewProxy(41_002);
  assert.ok(proxy);
  assert.equal(proxy.url, "http://127.0.0.1:41002/");
  assert.equal(isPreviewNavigationAllowed(proxy, "http://127.0.0.1:41002/assets/app.js?v=1"), true);
  assert.equal(getDisplayedPreviewPath(proxy, "http://127.0.0.1:41002/docs/?q=1"), "/docs/");
  for (const candidate of [
    "http://127.0.0.1:41003/",
    "http://localhost:41002/",
    "http://[::1]:41002/",
    "https://127.0.0.1:41002/",
    "http://127.0.0.1:41002@elsewhere.example/",
  ]) {
    assert.equal(isPreviewNavigationAllowed(proxy, candidate), false, candidate);
  }
  for (const port of [0, 65_536, 1.5, Number.NaN]) {
    assert.equal(createLoopbackPreviewProxy(port), null);
  }
});

test("keeps the path proxy when the relay is missing, invalid, or fails", async () => {
  assert.equal(await openNativePreviewRelay(null, input()), null);
  const invalid = createRelay(async () => 41_002);
  const bad = { ...input(), tunnelPath: "/api/preview-tunnel/../x" };
  assert.equal(await openNativePreviewRelay(invalid.relay, bad), null);
  assert.deepEqual(invalid.opened, []);
  const failing = createRelay(async () => {
    throw new Error("Could not bind");
  });
  assert.equal(await openNativePreviewRelay(failing.relay, input()), null);
  assert.deepEqual(failing.closed, []);
  const badPort = createRelay(async () => 0);
  assert.equal(await openNativePreviewRelay(badPort.relay, input()), null);
  assert.deepEqual(badPort.closed, [0]);
});

test("opens with the session credential and closes once", async () => {
  const controller = new AbortController();
  const { relay, opened, closed } = createRelay(async () => 41_002);
  const tunnel = await openNativePreviewRelay(relay, input(controller.signal));
  assert.equal(tunnel?.proxy.url, "http://127.0.0.1:41002/");
  assert.deepEqual(opened, [["https://machine.example:8443", "test-bearer", tunnelPath]]);
  await tunnel?.close();
  await tunnel?.close();
  controller.abort();
  assert.deepEqual(closed, [41_002]);
});

test("closes the relay when the session ends", async () => {
  const controller = new AbortController();
  const { relay, closed } = createRelay(async () => 41_002);
  const tunnel = await openNativePreviewRelay(relay, input(controller.signal));
  assert.ok(tunnel);
  controller.abort();
  await tunnel.close();
  assert.deepEqual(closed, [41_002]);
});

test("does not open after the session ends and closes a relay that opens late", async () => {
  const ended = new AbortController();
  ended.abort();
  const unused = createRelay(async () => 41_002);
  assert.equal(await openNativePreviewRelay(unused.relay, input(ended.signal)), null);
  assert.deepEqual(unused.opened, []);

  const controller = new AbortController();
  const opening = Promise.withResolvers<number>();
  const late = createRelay(() => opening.promise);
  const result = openNativePreviewRelay(late.relay, input(controller.signal));
  controller.abort();
  opening.resolve(41_002);
  assert.equal(await result, null);
  assert.deepEqual(late.closed, [41_002]);
});
