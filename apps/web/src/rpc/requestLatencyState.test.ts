import { ORCHESTRATION_V2_WS_METHODS, WS_METHODS } from "@t3tools/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  acknowledgeRpcRequest,
  subscribeSlowRpcAckRequests,
  trackRpcRequestSent,
  type SlowRpcAckRequest,
} from "./requestLatencyState";

describe("requestLatencyState", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("warns after 15s for normal RPCs and clears when acknowledged", () => {
    let latest: ReadonlyArray<SlowRpcAckRequest> = [];
    const unsubscribe = subscribeSlowRpcAckRequests((requests) => {
      latest = requests;
    });

    trackRpcRequestSent("req-normal", WS_METHODS.vcsListRefs);
    vi.advanceTimersByTime(14_999);
    expect(latest).toHaveLength(0);

    vi.advanceTimersByTime(1);
    expect(latest).toHaveLength(1);
    expect(latest[0]?.requestId).toBe("req-normal");
    expect(latest[0]?.thresholdMs).toBe(15_000);

    acknowledgeRpcRequest("req-normal");
    expect(latest).toHaveLength(0);
    unsubscribe();
  });

  it.each([
    WS_METHODS.vcsPull,
    WS_METHODS.vcsCreateWorktree,
    WS_METHODS.vcsRemoveWorktree,
    WS_METHODS.providerAuthLogout,
    WS_METHODS.providerInstallRemove,
    WS_METHODS.serverSearchAcpRegistry,
    WS_METHODS.serverDiscoverSourceControl,
    ORCHESTRATION_V2_WS_METHODS.launchThread,
  ])("gives long-running RPC %s a 120s threshold before warning", (method) => {
    let latest: ReadonlyArray<SlowRpcAckRequest> = [];
    const unsubscribe = subscribeSlowRpcAckRequests((requests) => {
      latest = requests;
    });
    const requestId = `req-${method}`;

    trackRpcRequestSent(requestId, method);
    vi.advanceTimersByTime(60_000);
    expect(latest).toHaveLength(0);

    vi.advanceTimersByTime(60_000);
    expect(latest).toHaveLength(1);
    expect(latest[0]?.thresholdMs).toBe(120_000);

    acknowledgeRpcRequest(requestId);
    expect(latest).toHaveLength(0);
    unsubscribe();
  });
});
