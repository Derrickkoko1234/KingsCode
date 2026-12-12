import { afterEach, describe, expect, it, vi } from "vitest";

import { setKingsCodeDaemonBootstrap } from "@kingscode/client/daemonBootstrap";
import {
  discoverKingsCodeLocalEnvironment,
  resolveKingsCodeLocalEnvironment,
} from "./localEnvironmentIdentity";

const BOOTSTRAP = {
  httpUrl: "http://127.0.0.1:4100/",
  wsUrl: "ws://127.0.0.1:4100/ws",
  token: "t",
};
const ENV_ID = "3f1c2a4e-8d5b-4c7a-9e2f-1b6d0a7c5e93";

function mockDescriptorFetch(body: unknown, ok = true) {
  const fetchMock = vi.fn(async () => ({ ok, json: async () => body }) as Response);
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  setKingsCodeDaemonBootstrap(null);
});

describe("discoverKingsCodeLocalEnvironment", () => {
  it("reads the descriptor without credentials", async () => {
    const fetchMock = mockDescriptorFetch({ environmentId: ENV_ID, label: "build-box" });
    setKingsCodeDaemonBootstrap(BOOTSTRAP);

    const identity = await discoverKingsCodeLocalEnvironment(BOOTSTRAP);

    expect(identity).toEqual({ environmentId: ENV_ID, label: "build-box" });
    expect(fetchMock).toHaveBeenCalledWith(
      "http://127.0.0.1:4100/.well-known/t3/environment",
      expect.objectContaining({ credentials: "omit" }),
    );
  });

  it("times out while reading a stalled descriptor body", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => ({
      ok: true,
      json: () =>
        new Promise((_resolve, reject) => {
          init.signal?.addEventListener("abort", () => reject(new Error("aborted")));
        }),
    }));
    const discovery = discoverKingsCodeLocalEnvironment(BOOTSTRAP);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(await discovery).toBeNull();
  });

  it("returns null for a failed or malformed descriptor", async () => {
    mockDescriptorFetch({}, false);
    expect(await discoverKingsCodeLocalEnvironment(BOOTSTRAP)).toBeNull();
    mockDescriptorFetch({ label: "no id" });
    expect(await discoverKingsCodeLocalEnvironment(BOOTSTRAP)).toBeNull();
  });
});

describe("resolveKingsCodeLocalEnvironment", () => {
  it("reuses the identity discovered for the same daemon", async () => {
    setKingsCodeDaemonBootstrap(BOOTSTRAP);
    mockDescriptorFetch({ environmentId: ENV_ID, label: "build-box" });
    await discoverKingsCodeLocalEnvironment(BOOTSTRAP);
    const fetchMock = mockDescriptorFetch({ environmentId: "other", label: "other" });

    const identity = await resolveKingsCodeLocalEnvironment(BOOTSTRAP);

    expect(identity).toEqual({ environmentId: ENV_ID, label: "build-box" });
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
