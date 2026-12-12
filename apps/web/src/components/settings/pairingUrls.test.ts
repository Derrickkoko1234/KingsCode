import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { resolveRemotePairingTarget } from "@t3tools/shared/remote";

import { resolveDesktopPairingUrl, resolveHostedPairingUrl } from "./pairingUrls";

describe("settings pairing URL helpers", () => {
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it("uses direct backend pairing URLs for HTTP endpoints", () => {
    expect(resolveHostedPairingUrl("http://192.168.1.44:3773", "PAIRCODE")).toBeNull();
    expect(resolveDesktopPairingUrl("http://192.168.1.44:3773", "PAIRCODE")).toBe(
      "http://192.168.1.44:3773/pair#token=PAIRCODE",
    );
  });

  it("uses hosted pairing URLs for HTTPS endpoints", () => {
    vi.stubEnv("VITE_HOSTED_APP_URL", "https://preview.t3.codes");

    expect(resolveHostedPairingUrl("https://host.tailnet.example.ts.net:3773", "PAIRCODE")).toBe(
      "https://preview.t3.codes/pair?host=https%3A%2F%2Fhost.tailnet.example.ts.net%3A3773#token=PAIRCODE",
    );
  });

  it("keeps the selected backend route first in direct and hosted links", () => {
    vi.stubEnv("VITE_HOSTED_APP_URL", "https://preview.t3.codes");
    const tailscale = "https://host.tailnet.ts.net";
    const lan = "http://192.168.1.44:3773";
    const proxy = "https://proxy.example.com";
    const endpoints = [lan, tailscale, proxy];

    const direct = resolveDesktopPairingUrl(lan, "PAIRCODE", endpoints);
    expect(resolveRemotePairingTarget({ pairingUrl: direct }).routes).toEqual(endpoints);

    const hosted = resolveHostedPairingUrl(tailscale, "PAIRCODE", endpoints);
    expect(hosted).toBe(
      "https://preview.t3.codes/pair?host=https%3A%2F%2Fhost.tailnet.ts.net#token=PAIRCODE&route=http%3A%2F%2F192.168.1.44%3A3773&route=https%3A%2F%2Fproxy.example.com",
    );
    expect(resolveRemotePairingTarget({ pairingUrl: hosted! }).routes).toEqual([
      tailscale,
      lan,
      proxy,
    ]);
  });
});
