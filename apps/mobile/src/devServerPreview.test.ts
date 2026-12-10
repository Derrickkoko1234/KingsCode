// Covers input validation and the credential-sensitive preview behavior.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  createPreviewProxy,
  getDisplayedPreviewPath,
  isPreviewNavigationAllowed,
  parsePreviewPort,
  watchPreviewTunnel,
  type PreviewTunnel,
} from "./devServerPreview.ts";

const proxy = createPreviewProxy("https://machine.example:8443", "/api/preview-proxy/test-token/");
assert.ok(proxy);

test("validates decimal ports including the endpoints", () => {
  assert.equal(parsePreviewPort("1"), 1);
  assert.equal(parsePreviewPort("65535"), 65_535);
  assert.equal(parsePreviewPort(" 03000 "), 3_000);
  for (const invalid of ["", "0", "65536", "-1", "+1", "3e3", "3.5", "0x10", "12 34"]) {
    assert.equal(parsePreviewPort(invalid), null);
  }
});

test("constructs the capability URL on the pairing origin", () => {
  assert.equal(proxy.url, "https://machine.example:8443/api/preview-proxy/test-token/");
  assert.equal(createPreviewProxy(proxy.origin, "/api/preview-proxy/test-token"), null);
  assert.equal(createPreviewProxy(proxy.origin, "//elsewhere.example/dev/"), null);
  assert.equal(createPreviewProxy(proxy.origin, "/api/preview-proxy/../"), null);
  assert.equal(createPreviewProxy("file:///tmp", proxy.pathPrefix), null);
  assert.equal(
    createPreviewProxy("http://[::1]:8800", proxy.pathPrefix)?.origin,
    "http://[::1]:8800",
  );
});

test("allows only the exact origin and slash-delimited proxy path", () => {
  assert.equal(isPreviewNavigationAllowed(proxy, proxy.url), true);
  assert.equal(isPreviewNavigationAllowed(proxy, proxy.url + "app/?query=1#fragment"), true);
  for (const candidate of [
    proxy.url.slice(0, -1),
    proxy.url.replace("test-token/", "test-tokenevil/"),
    proxy.url.replace("test-token/", "another-token/"),
    proxy.url.replace("machine.example", "other.example"),
    proxy.url.replace(":8443", ":8444"),
    proxy.url.replace("https:", "http:"),
    proxy.url.replace("machine.example", "machine.example@other.example"),
    proxy.url + "../another-token/",
    proxy.url + "%2e%2e/another-token/",
    proxy.url + "..\\another-token/",
    proxy.origin + "/settings",
    "about:blank",
    "file:///app",
    "mailto:person@example.com",
    "javascript:void(0)",
    "not a URL",
  ]) {
    assert.equal(isPreviewNavigationAllowed(proxy, candidate), false);
  }
});

test("shows only the dev server path and hides a reflected capability", () => {
  assert.equal(getDisplayedPreviewPath(proxy, proxy.url), "/");
  assert.equal(
    getDisplayedPreviewPath(proxy, proxy.url + "docs/a%20b?search=test-token#test-token"),
    "/docs/a%20b",
  );
  assert.equal(getDisplayedPreviewPath(proxy, proxy.url + "echo/%74est-token%ZZ"), "/");
  assert.equal(getDisplayedPreviewPath(proxy, proxy.url.replace("test-token", "other")), null);
});

test("closes a late open reply once without publishing its URL", async () => {
  const { promise, resolve } = Promise.withResolvers<PreviewTunnel>();
  let closed = 0;
  const dispose = watchPreviewTunnel(
    () => promise,
    () => assert.fail("Disposed preview must not become visible."),
    () => assert.fail("Unexpected error."),
  );
  dispose();
  resolve({ proxy, close: async () => void (closed += 1) });
  await promise;
  dispose();
  assert.equal(closed, 1);
});

test("publishes the current preview and closes it once on disposal", async () => {
  const closed: string[] = [];
  const tunnel = Promise.resolve({ proxy, close: async () => void closed.push("closed") });
  const ready = Promise.withResolvers<typeof proxy>();
  const dispose = watchPreviewTunnel(() => tunnel, ready.resolve, ready.reject);
  assert.equal(await ready.promise, proxy);
  dispose();
  dispose();
  assert.deepEqual(closed, ["closed"]);
});

test("reports failed opens only while the attempt is current", async () => {
  const opening = Promise.withResolvers<PreviewTunnel>();
  let errors = 0;
  const onError = () => (errors += 1);
  const onReady = () => assert.fail("Unexpected preview.");
  watchPreviewTunnel(() => opening.promise, onReady, onError);
  const dispose = watchPreviewTunnel(() => opening.promise, onReady, onError);
  dispose();
  opening.reject(new Error("Open failed"));
  await opening.promise.catch(() => {});
  assert.equal(errors, 1);
});
