import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { DaemonBootstrap } from "@kingscode/protocol";

import { KingsCodeDaemonClient } from "./daemonClient";

type EventListener = (event: unknown) => void;

class FakeWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  static instances: Array<FakeWebSocket> = [];

  readonly url: string;
  readyState = FakeWebSocket.CONNECTING;
  binaryType = "blob";
  readonly sent: Array<string | ArrayBufferLike> = [];
  closeCalls = 0;
  private readonly listeners = new Map<string, Set<EventListener>>();

  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type: string, listener: EventListener): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(data: string | ArrayBufferLike): void {
    this.sent.push(data);
  }

  close(): void {
    this.closeCalls += 1;
    if (this.readyState === FakeWebSocket.CLOSED) {
      return;
    }
    this.readyState = FakeWebSocket.CLOSED;
    this.dispatch("close", {});
  }

  emitOpen(): void {
    this.readyState = FakeWebSocket.OPEN;
    this.dispatch("open", {});
  }

  emitMessage(data: unknown): void {
    this.dispatch("message", { data });
  }

  emitClose(): void {
    this.readyState = FakeWebSocket.CLOSED;
    this.dispatch("close", {});
  }

  private dispatch(type: string, event: unknown): void {
    const set = this.listeners.get(type);
    if (!set) {
      return;
    }
    for (const listener of set) {
      listener(event);
    }
  }
}

const SAMPLE_BOOTSTRAP: DaemonBootstrap = {
  httpUrl: "http://127.0.0.1:43123",
  wsUrl: "ws://127.0.0.1:43123/ws",
  token: "test-token",
  protocolVersion: 1,
};

function authenticateSocket(ws: FakeWebSocket): void {
  ws.emitOpen();
  ws.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
}

describe("KingsCodeDaemonClient", () => {
  beforeEach(() => {
    FakeWebSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeWebSocket);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("counts inbound text and binary frames", async () => {
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws = FakeWebSocket.instances[0];
    expect(ws).toBeDefined();
    authenticateSocket(ws!);
    await connectPromise;

    // auth_ok counts as frame #1
    expect(client.getInboundFrameCount()).toBe(1);

    const rpcPromise = client.request<{ ok: boolean }>("system.info", {});
    await Promise.resolve();
    const reqFrame = JSON.parse(String(ws!.sent[1])) as { id: string };
    ws!.emitMessage(
      JSON.stringify({ type: "res", id: reqFrame.id, ok: true, result: { ok: true } }),
    );
    await expect(rpcPromise).resolves.toEqual({ ok: true });
    expect(client.getInboundFrameCount()).toBe(2);

    const ptyId = new TextEncoder().encode("pty-1");
    const binaryFrame = new Uint8Array(2 + ptyId.byteLength + 2);
    binaryFrame[0] = 1;
    binaryFrame[1] = ptyId.byteLength;
    binaryFrame.set(ptyId, 2);
    binaryFrame.set([65, 66], 2 + ptyId.byteLength);
    ws!.emitMessage(binaryFrame.buffer);
    expect(client.getInboundFrameCount()).toBe(3);

    client.dispose();
  });

  it("resetConnection closes the active socket, cancels reconnect timers, rejects pending RPCs, and opens a fresh socket next", async () => {
    vi.useFakeTimers();
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);

    const connect1 = client.ensureConnected();
    const ws1 = FakeWebSocket.instances[0]!;
    authenticateSocket(ws1);
    await connect1;
    expect(client.getState()).toBe("connected");

    // Simulate an unexpected disconnect that schedules an automatic reconnect, then reset.
    const pendingBeforeDrop = client.request("git.diff_preview", {});
    await Promise.resolve();
    ws1.emitClose();
    await expect(pendingBeforeDrop).rejects.toThrow("KingsCode daemon socket disconnected");
    expect(client.getState()).toBe("disconnected");

    client.resetConnection("KingsCode session closed");
    vi.advanceTimersByTime(5_000);
    // Reconnect timer scheduled by ws1 close was cancelled by resetConnection.
    expect(FakeWebSocket.instances).toHaveLength(1);

    // Connect a fresh socket, hold an in-flight RPC, then resetConnection mid-flight.
    const connect2 = client.ensureConnected();
    expect(FakeWebSocket.instances).toHaveLength(2);
    const ws2 = FakeWebSocket.instances[1]!;
    authenticateSocket(ws2);
    await connect2;
    expect(client.getState()).toBe("connected");

    const stalledRpc = client.request("turn.steer", {});
    await Promise.resolve();
    client.resetConnection("Session timed out");
    await expect(stalledRpc).rejects.toThrow("Session timed out");
    expect(ws2.closeCalls).toBe(1);
    expect(client.getState()).toBe("disconnected");

    // Next ensureConnected() opens a brand-new WebSocket instead of reusing ws2.
    const connect3 = client.ensureConnected();
    expect(FakeWebSocket.instances).toHaveLength(3);
    authenticateSocket(FakeWebSocket.instances[2]!);
    await connect3;
    expect(client.getState()).toBe("connected");

    client.dispose();
  });

  it("keeps a request pending past the old 30s cutoff while the daemon answers pings", async () => {
    vi.useFakeTimers();
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws = FakeWebSocket.instances[0]!;
    authenticateSocket(ws);
    await connectPromise;

    const rpcPromise = client.request<{ ok: boolean }>("turn.queue_start", { threadId: "t-1" });
    await Promise.resolve();
    const request = JSON.parse(String(ws.sent.at(-1))) as { id: string; method: string };
    expect(request.method).toBe("turn.queue_start");

    // 40 seconds pass. Every heartbeat gets a frame back, so the socket stays healthy and the
    // request is never failed by a client-side timer.
    for (let i = 0; i < 8; i += 1) {
      await vi.advanceTimersByTimeAsync(5_000);
      const ping = JSON.parse(String(ws.sent.at(-1))) as { id: string; method?: string };
      if (ping.method === "system.ping") {
        ws.emitMessage(
          JSON.stringify({ type: "res", id: ping.id, ok: true, result: { ok: true } }),
        );
      }
    }

    ws.emitMessage(JSON.stringify({ type: "res", id: request.id, ok: true, result: { ok: true } }));
    await expect(rpcPromise).resolves.toEqual({ ok: true });
    expect(client.getState()).toBe("connected");

    client.dispose();
  });

  it("drops the connection and rejects pending requests when the daemon stops answering", async () => {
    vi.useFakeTimers();
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws = FakeWebSocket.instances[0]!;
    authenticateSocket(ws);
    await connectPromise;

    const rpcPromise = client.request("turn.send", {});
    const rejection = expect(rpcPromise).rejects.toThrow("stopped responding for 15s");

    // Heartbeat pings go unanswered for 15 seconds.
    await vi.advanceTimersByTimeAsync(15_000);
    await rejection;
    expect(client.getState()).toBe("disconnected");
    expect(ws.closeCalls).toBe(1);

    client.dispose();
  });
});
