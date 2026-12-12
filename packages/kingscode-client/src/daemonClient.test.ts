import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { DaemonBootstrap, DurableEvent, ThreadSubscribeResult } from "@kingscode/protocol";

import { KingsCodeDaemonClient } from "./daemonClient.ts";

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
};

function authenticateSocket(ws: FakeWebSocket): void {
  ws.emitOpen();
  ws.emitMessage(JSON.stringify({ type: "auth_ok", protocol_version: 1 }));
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

  it("uses the supplied auth token and reports the request lifecycle", async () => {
    const latencyReporter = { trackRpcRequestSent: vi.fn(), acknowledgeRpcRequest: vi.fn() };
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP, { latencyReporter });
    try {
      const connecting = client.ensureConnected();
      const ws = FakeWebSocket.instances[0]!;
      authenticateSocket(ws);
      await connecting;
      expect(JSON.parse(String(ws.sent[0]))).toEqual({
        type: "auth",
        token: SAMPLE_BOOTSTRAP.token,
      });

      const request = client.request("system.info", {});
      await Promise.resolve();
      const { id } = JSON.parse(String(ws.sent[1])) as { id: string };
      expect(latencyReporter.trackRpcRequestSent).toHaveBeenCalledExactlyOnceWith(
        id,
        "system.info",
      );
      expect(latencyReporter.acknowledgeRpcRequest).not.toHaveBeenCalled();

      ws.emitMessage(JSON.stringify({ type: "res", id, ok: true, result: null }));
      await expect(request).resolves.toBeNull();
      expect(latencyReporter.acknowledgeRpcRequest).toHaveBeenCalledExactlyOnceWith(id);
    } finally {
      client.dispose();
    }
  });

  it("fails requests on a closed socket when the host owns reconnects", async () => {
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP, {
      reconnectOnRequest: false,
    });
    try {
      const connected = client.ensureConnected();
      const socket = FakeWebSocket.instances[0]!;
      authenticateSocket(socket);
      await connected;
      const request = client.request("system.info");
      const { id } = JSON.parse(String(socket.sent[1])) as { id: string };
      socket.emitMessage(JSON.stringify({ type: "res", id, ok: true, result: null }));
      await expect(request).resolves.toBeNull();

      client.resetConnection();
      await expect(client.request("turn.send")).rejects.toThrow("The machine is disconnected.");
      expect(FakeWebSocket.instances).toHaveLength(1);
    } finally {
      client.dispose();
    }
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

  it("forwards incremental durable events, deduplicates old seqs, and resumes from lastSeq on reconnect without retaining snapshot arrays", async () => {
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws1 = FakeWebSocket.instances[0]!;
    authenticateSocket(ws1);
    await connectPromise;

    const snapshots: ThreadSubscribeResult[] = [];
    const receivedEvents: Array<{ seq: number; event: DurableEvent }> = [];
    const unsubscribe = client.subscribeThread("thread-1", {
      onInitialSnapshot: (snapshot) => snapshots.push(snapshot),
      onEvent: (seq, event) => receivedEvents.push({ seq, event }),
      onDeltas: () => undefined,
    });

    await Promise.resolve();
    const subReq = JSON.parse(String(ws1.sent.at(-1))) as {
      id: string;
      method: string;
      params: { threadId: string; afterSeq: number };
    };
    expect(subReq.method).toBe("thread.subscribe");
    expect(subReq.params).toEqual({ threadId: "thread-1", afterSeq: 0 });

    const initialEvents = [
      {
        threadId: "thread-1",
        seq: 1,
        turnId: "turn-1",
        event: {
          kind: "user_message" as const,
          turn_id: "turn-1",
          message_id: "msg-1",
          text: "hello",
          attachments: [],
        },
        createdAtMs: 1_000,
      },
    ];
    ws1.emitMessage(
      JSON.stringify({
        type: "res",
        id: subReq.id,
        ok: true,
        result: {
          thread: { id: "thread-1" },
          turns: [],
          events: initialEvents,
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 1,
        },
      }),
    );
    await Promise.resolve();
    expect(snapshots).toHaveLength(1);

    // Duplicate seq <= 1 is ignored.
    ws1.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-1",
        seq: 1,
        event: {
          kind: "message_completed",
          turn_id: "turn-1",
          message_id: "msg-a",
          content_index: 0,
          text: "duplicate",
        },
      }),
    );
    // New seq 2 and 3 are forwarded incrementally.
    ws1.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-1",
        seq: 2,
        event: {
          kind: "message_completed",
          turn_id: "turn-1",
          message_id: "msg-2",
          content_index: 0,
          text: "world",
        },
      }),
    );
    ws1.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-1",
        seq: 3,
        event: {
          kind: "turn_completed",
          turn_id: "turn-1",
          finished_at_ms: 2_000,
        },
      }),
    );

    expect(receivedEvents.map((entry) => entry.seq)).toEqual([2, 3]);
    // Verify the internal subscription entry keeps no retained snapshot object.
    const internalSub = (
      client as unknown as { threadSubs: Map<string, Record<string, unknown>> }
    ).threadSubs.get("thread-1");
    expect(internalSub).toBeDefined();
    expect("latestSnapshot" in internalSub!).toBe(false);
    expect(internalSub!.lastSeq).toBe(3);

    // Trigger resync_required and verify afterSeq resumes from lastSeq (3).
    ws1.emitMessage(JSON.stringify({ type: "resync_required", thread_id: "thread-1" }));
    await Promise.resolve();
    const resyncReq = JSON.parse(String(ws1.sent.at(-1))) as {
      id: string;
      method: string;
      params: { threadId: string; afterSeq: number };
    };
    expect(resyncReq.method).toBe("thread.subscribe");
    expect(resyncReq.params).toEqual({ threadId: "thread-1", afterSeq: 3 });

    unsubscribe();
    client.dispose();
  });

  it("hydrates late-joining listeners without retaining events and supports liveOnlyIfInitialized", async () => {
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws = FakeWebSocket.instances[0]!;
    authenticateSocket(ws);
    await connectPromise;

    const eventsA: number[] = [];
    const unsubA = client.subscribeThread("thread-2", {
      onInitialSnapshot: () => undefined,
      onEvent: (seq) => eventsA.push(seq),
      onDeltas: () => undefined,
    });
    await Promise.resolve();
    const req1 = JSON.parse(String(ws.sent.at(-1))) as { id: string };
    ws.emitMessage(
      JSON.stringify({
        type: "res",
        id: req1.id,
        ok: true,
        result: {
          thread: { id: "thread-2" },
          turns: [],
          events: [],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 5,
        },
      }),
    );
    await Promise.resolve();

    // liveOnlyIfInitialized joins immediately without sending another thread.subscribe RPC.
    const sentBeforeLiveJoin = ws.sent.length;
    const eventsLiveOnly: number[] = [];
    const snapshotsLiveOnly: ThreadSubscribeResult[] = [];
    const unsubLiveOnly = client.subscribeThread(
      "thread-2",
      {
        onInitialSnapshot: (snapshot) => snapshotsLiveOnly.push(snapshot),
        onEvent: (seq) => eventsLiveOnly.push(seq),
        onDeltas: () => undefined,
      },
      { liveOnlyIfInitialized: true },
    );
    expect(ws.sent.length).toBe(sentBeforeLiveJoin);
    expect(snapshotsLiveOnly).toHaveLength(0);

    // Full late joiner triggers a fresh replay from afterSeq: 0 and bridges any gap to existing listeners.
    const snapshotsB: ThreadSubscribeResult[] = [];
    const eventsB: number[] = [];
    const unsubB = client.subscribeThread("thread-2", {
      onInitialSnapshot: (snapshot) => snapshotsB.push(snapshot),
      onEvent: (seq) => eventsB.push(seq),
      onDeltas: () => undefined,
    });
    await Promise.resolve();
    const req2 = JSON.parse(String(ws.sent.at(-1))) as {
      id: string;
      method: string;
      params: { threadId: string; afterSeq: number };
    };
    expect(req2.method).toBe("thread.subscribe");
    expect(req2.params).toEqual({ threadId: "thread-2", afterSeq: 0 });

    // Simulate seq 7 arriving live before the late-join snapshot (lastReplayedSeq: 6) resolves.
    ws.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-2",
        seq: 7,
        event: { kind: "turn_completed", turn_id: "turn-1", finished_at_ms: 3_000 },
      }),
    );
    ws.emitMessage(
      JSON.stringify({
        type: "res",
        id: req2.id,
        ok: true,
        result: {
          thread: { id: "thread-2" },
          turns: [],
          events: [
            {
              threadId: "thread-2",
              seq: 6,
              turnId: "turn-1",
              event: {
                kind: "message_completed",
                turn_id: "turn-1",
                message_id: "m-6",
                content_index: 0,
                text: "gap",
              },
              createdAtMs: 2_500,
            },
          ],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 6,
        },
      }),
    );
    await Promise.resolve();

    // `seq: 7` arrived live before `thread.subscribe` returned `lastReplayedSeq: 6`;
    // the missing gap event (`seq: 6`) is still forwarded to existing listeners without duplicating `7`.
    expect(snapshotsB).toHaveLength(1);
    expect(eventsB).toEqual([7]);
    expect(eventsA).toEqual([7, 6]);
    expect(eventsLiveOnly).toEqual([7, 6]);

    // Subsequent event seq 8 reaches all three listeners.
    ws.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-2",
        seq: 8,
        event: { kind: "turn_completed", turn_id: "turn-2", finished_at_ms: 4_000 },
      }),
    );
    expect(eventsA).toEqual([7, 6, 8]);
    expect(eventsLiveOnly).toEqual([7, 6, 8]);
    expect(eventsB).toEqual([7, 8]);

    unsubA();
    unsubLiveOnly();
    unsubB();
    client.dispose();
  });

  it("cleans up the subscription and sends thread.unsubscribe when a late joiner fails with DaemonRpcError after the original listener unsubscribes", async () => {
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws = FakeWebSocket.instances[0]!;
    authenticateSocket(ws);
    await connectPromise;

    const unsubA = client.subscribeThread("thread-rpc-err", {
      onInitialSnapshot: () => undefined,
      onEvent: () => undefined,
      onDeltas: () => undefined,
    });
    await Promise.resolve();
    const req1 = JSON.parse(String(ws.sent.at(-1))) as { id: string };
    ws.emitMessage(
      JSON.stringify({
        type: "res",
        id: req1.id,
        ok: true,
        result: {
          thread: { id: "thread-rpc-err" },
          turns: [],
          events: [],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 2,
        },
      }),
    );
    await Promise.resolve();

    const errorsB: Error[] = [];
    const unsubB = client.subscribeThread("thread-rpc-err", {
      onInitialSnapshot: () => undefined,
      onEvent: () => undefined,
      onDeltas: () => undefined,
      onError: (err) => errorsB.push(err),
    });
    await Promise.resolve();
    const req2 = JSON.parse(String(ws.sent.at(-1))) as { id: string; method: string };
    expect(req2.method).toBe("thread.subscribe");

    // Original listener unsubscribes while late joiner hydration is in flight.
    unsubA();
    const sentBeforeError = ws.sent.length;

    // Late joiner's subscribe RPC fails with DaemonRpcError.
    ws.emitMessage(
      JSON.stringify({
        type: "res",
        id: req2.id,
        ok: false,
        error: { code: "not_found", message: "Thread not found" },
      }),
    );
    await Promise.resolve();
    await Promise.resolve();

    expect(errorsB).toHaveLength(1);
    expect(errorsB[0]?.message).toBe("Thread not found");

    const postErrorFrames = ws.sent
      .slice(sentBeforeError)
      .map((raw) => JSON.parse(String(raw)) as { method: string; params?: { threadId?: string } });
    expect(postErrorFrames).toEqual([
      expect.objectContaining({
        method: "thread.unsubscribe",
        params: { threadId: "thread-rpc-err" },
      }),
    ]);

    // A subsequent subscribe treats the thread as a fresh subscription rather than leaking the dead one.
    const unsubC = client.subscribeThread("thread-rpc-err", {
      onInitialSnapshot: () => undefined,
      onEvent: () => undefined,
      onDeltas: () => undefined,
    });
    await Promise.resolve();
    const reqC = JSON.parse(String(ws.sent.at(-1))) as {
      method: string;
      params: { threadId: string; afterSeq: number };
    };
    expect(reqC.method).toBe("thread.subscribe");
    expect(reqC.params).toEqual({ threadId: "thread-rpc-err", afterSeq: 0 });

    unsubB();
    unsubC();
    client.dispose();
  });

  it("retries late-join hydration across WebSocket disconnect and reconnect without manual re-subscription", async () => {
    vi.useFakeTimers();
    const client = new KingsCodeDaemonClient(() => SAMPLE_BOOTSTRAP);
    const connectPromise = client.ensureConnected();
    const ws1 = FakeWebSocket.instances[0]!;
    authenticateSocket(ws1);
    await connectPromise;

    const eventsA: number[] = [];
    const unsubA = client.subscribeThread("thread-reconn", {
      onInitialSnapshot: () => undefined,
      onEvent: (seq) => eventsA.push(seq),
      onDeltas: () => undefined,
    });
    await Promise.resolve();
    const req1 = JSON.parse(String(ws1.sent.at(-1))) as { id: string };
    ws1.emitMessage(
      JSON.stringify({
        type: "res",
        id: req1.id,
        ok: true,
        result: {
          thread: { id: "thread-reconn" },
          turns: [],
          events: [],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 5,
        },
      }),
    );
    await Promise.resolve();

    const snapshotsB: ThreadSubscribeResult[] = [];
    const eventsB: number[] = [];
    const errorsB: Error[] = [];
    const unsubB = client.subscribeThread("thread-reconn", {
      onInitialSnapshot: (snapshot) => snapshotsB.push(snapshot),
      onEvent: (seq) => eventsB.push(seq),
      onDeltas: () => undefined,
      onError: (err) => errorsB.push(err),
    });
    await Promise.resolve();

    // Disconnect mid-hydrateLateJoiner before req2 gets a response.
    ws1.emitClose();
    await Promise.resolve();
    await Promise.resolve();
    expect(errorsB).toHaveLength(0);
    expect(snapshotsB).toHaveLength(0);

    // Advance reconnect timer so ws2 connects and authenticates.
    vi.advanceTimersByTime(250);
    expect(FakeWebSocket.instances).toHaveLength(2);
    const ws2 = FakeWebSocket.instances[1]!;
    authenticateSocket(ws2);
    await Promise.resolve();
    await Promise.resolve();

    const sentFrames = ws2.sent
      .map(
        (raw) =>
          JSON.parse(String(raw)) as {
            type: string;
            id?: string;
            method?: string;
            params?: { threadId?: string; afterSeq?: number };
          },
      )
      .filter((frame) => frame.type === "req" && frame.method === "thread.subscribe");
    const lateJoinReq = sentFrames.find((frame) => frame.params?.afterSeq === 0);
    expect(lateJoinReq).toBeDefined();

    ws2.emitMessage(
      JSON.stringify({
        type: "res",
        id: lateJoinReq!.id,
        ok: true,
        result: {
          thread: { id: "thread-reconn" },
          turns: [],
          events: [],
          inFlight: { messages: [], pendingApprovals: [] },
          lastReplayedSeq: 5,
        },
      }),
    );
    await Promise.resolve();

    expect(snapshotsB).toHaveLength(1);
    expect(errorsB).toHaveLength(0);

    // Subsequent live event on ws2 is delivered to the recovered late joiner.
    ws2.emitMessage(
      JSON.stringify({
        type: "event",
        topic: "thread:thread-reconn",
        seq: 6,
        event: { kind: "turn_completed", turn_id: "turn-2", finished_at_ms: 5_000 },
      }),
    );
    expect(eventsB).toEqual([6]);
    expect(eventsA).toEqual([6]);

    unsubA();
    unsubB();
    client.dispose();
  });
});
