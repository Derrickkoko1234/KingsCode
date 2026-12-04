/**
 * Typed WebSocket client communicating with the embedded KingsCode Rust daemon
 * via `@kingscode/protocol`, with first-frame auth, request/response correlation,
 * delta batching, exponential reconnect, and `afterSeq` resync replay.
 */
import type {
  ClientFrame,
  DaemonBootstrap,
  DurableEvent,
  EphemeralDelta,
  InFlightSnapshot,
  PendingApproval,
  Project,
  RpcError,
  ServerFrame,
  Thread,
  ThreadEventRecord,
  ThreadSubscribeResult,
  ThreadsSubscribeResult,
  Turn,
} from "@kingscode/protocol";

import { getKingsCodeDaemonBootstrap } from "./daemonBootstrap";
import { DeltaBatcher } from "./deltaBatcher";

const INITIAL_RECONNECT_MS = 250;
const MAX_RECONNECT_MS = 5_000;
const REQUEST_TIMEOUT_MS = 30_000;
const AUTH_TIMEOUT_MS = 5_000;

export type DaemonConnectionState = "disconnected" | "connecting" | "connected";

export class DaemonRpcError extends Error {
  readonly code: string;

  constructor(error: RpcError) {
    super(error.message);
    this.name = "DaemonRpcError";
    this.code = error.code;
  }
}

/** The client stopped waiting for an RPC; the daemon may still be running it. */
export class DaemonRpcTimeoutError extends Error {
  readonly method: string;
  readonly timeoutMs: number;

  constructor(method: string, timeoutMs: number) {
    super(`RPC '${method}' timed out after ${timeoutMs}ms`);
    this.name = "DaemonRpcTimeoutError";
    this.method = method;
    this.timeoutMs = timeoutMs;
  }
}

export interface DaemonRequestOptions {
  /** How long to wait for the reply. Defaults to 30 seconds. */
  readonly timeoutMs?: number;
}

export interface ThreadSubscriptionCallbacks {
  readonly onInitialSnapshot: (snapshot: ThreadSubscribeResult) => void;
  readonly onEvent: (seq: number, event: DurableEvent) => void;
  readonly onDeltas: (deltas: ReadonlyArray<EphemeralDelta>) => void;
  readonly onError?: (error: Error) => void;
}

export interface GlobalThreadsCallbacks {
  readonly onInitialSnapshot: (snapshot: ThreadsSubscribeResult) => void;
  readonly onEvent: (seq: number, event: DurableEvent) => void;
  readonly onError?: (error: Error) => void;
}

interface PendingRpc {
  readonly resolve: (value: unknown) => void;
  readonly reject: (error: Error) => void;
  readonly timeout: ReturnType<typeof setTimeout>;
}

interface ActiveThreadSubscription {
  readonly threadId: string;
  readonly batcher: DeltaBatcher;
  readonly listeners: Set<ThreadSubscriptionCallbacks>;
  /** Turns of content the first subscribe replays; undefined replays the whole thread. */
  readonly tailTurns: number | undefined;
  lastSeq: number;
  initialized: boolean;
  /** What a listener joining later starts from: the first replay plus every event since. */
  latestSnapshot: ThreadSubscribeResult | null;
}

export interface ThreadSubscriptionOptions {
  /** Replay only the newest this many turns' content; older turns come from `thread.history_page`. */
  readonly tailTurns?: number;
}

interface GlobalSubscriptionEntry {
  readonly callbacks: GlobalThreadsCallbacks;
}

export class KingsCodeDaemonClient {
  private readonly getBootstrap: () => DaemonBootstrap | null;
  private socket: WebSocket | null = null;
  private connectingSocket: WebSocket | null = null;
  private connectPromise: Promise<void> | null = null;
  private connectionState: DaemonConnectionState = "disconnected";
  private readonly stateListeners = new Set<(state: DaemonConnectionState) => void>();
  private readonly pendingRpcs = new Map<string, PendingRpc>();
  private readonly threadSubs = new Map<string, ActiveThreadSubscription>();
  private readonly globalSubs = new Set<GlobalSubscriptionEntry>();
  private readonly topicListeners = new Map<string, Set<(payload: unknown) => void>>();
  private readonly ptyBinaryListeners = new Map<string, Set<(bytes: Uint8Array) => void>>();
  private readonly earlyPtyBuffers = new Map<string, Array<Uint8Array>>();
  private inboundFrameCount = 0;
  private connectionEpoch = 0;
  private reconnectAttempt = 0;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(getBootstrap: () => DaemonBootstrap | null = getKingsCodeDaemonBootstrap) {
    this.getBootstrap = getBootstrap;
  }

  getState(): DaemonConnectionState {
    return this.connectionState;
  }

  getInboundFrameCount(): number {
    return this.inboundFrameCount;
  }

  onConnectionStateChange(listener: (state: DaemonConnectionState) => void): () => void {
    this.stateListeners.add(listener);
    listener(this.connectionState);
    return () => {
      this.stateListeners.delete(listener);
    };
  }

  async ensureConnected(): Promise<void> {
    if (this.disposed) {
      throw new Error("KingsCode daemon client is disposed");
    }
    if (this.connectionState === "connected" && this.socket?.readyState === WebSocket.OPEN) {
      return;
    }
    if (this.connectPromise) {
      return this.connectPromise;
    }

    const bootstrap = this.getBootstrap();
    if (!bootstrap) {
      throw new Error("KingsCode daemon bootstrap is unavailable");
    }

    const promise = this.openAndAuthenticate(bootstrap).finally(() => {
      if (this.connectPromise === promise) {
        this.connectPromise = null;
      }
    });
    this.connectPromise = promise;
    return promise;
  }

  /**
   * Closes the active or in-flight WebSocket and rejects pending RPCs so the next
   * `ensureConnected()` opens a fresh socket without losing active subscriptions.
   */
  resetConnection(reason = "KingsCode daemon connection reset"): void {
    this.connectionEpoch += 1;
    if (this.reconnectTimer !== null) {
      globalThis.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    const sockets = new Set<WebSocket>();
    if (this.socket) {
      sockets.add(this.socket);
    }
    if (this.connectingSocket) {
      sockets.add(this.connectingSocket);
    }
    this.socket = null;
    this.connectingSocket = null;
    this.connectPromise = null;
    this.reconnectAttempt = 0;
    this.setState("disconnected");
    this.rejectAllPending(new Error(reason));
    for (const ws of sockets) {
      try {
        ws.close();
      } catch {
        // Ignore close errors on already-closed or mock sockets.
      }
    }
  }

  async request<TResult>(
    method: string,
    params: unknown = {},
    options: DaemonRequestOptions = {},
  ): Promise<TResult> {
    await this.ensureConnected();
    return this.sendRpcOverOpenSocket<TResult>(method, params, options.timeoutMs);
  }

  subscribeGlobalThreads(callbacks: GlobalThreadsCallbacks): () => void {
    const entry: GlobalSubscriptionEntry = { callbacks };
    const shouldSubscribe = this.globalSubs.size === 0;
    this.globalSubs.add(entry);

    void this.ensureConnected()
      .then(() => {
        if (shouldSubscribe || this.globalSubs.has(entry)) {
          return this.sendRpcOverOpenSocket<ThreadsSubscribeResult>("threads.subscribe", {});
        }
        return null;
      })
      .then((snapshot) => {
        if (snapshot && this.globalSubs.has(entry)) {
          entry.callbacks.onInitialSnapshot(snapshot);
        }
      })
      .catch((error: unknown) => {
        const err = error instanceof Error ? error : new Error(String(error));
        entry.callbacks.onError?.(err);
      });

    return () => {
      this.globalSubs.delete(entry);
    };
  }

  subscribeThread(
    threadId: string,
    callbacks: ThreadSubscriptionCallbacks,
    options: ThreadSubscriptionOptions = {},
  ): () => void {
    let sub = this.threadSubs.get(threadId);
    const isNew = !sub;
    if (!sub) {
      const listeners = new Set<ThreadSubscriptionCallbacks>();
      const batcher = new DeltaBatcher((deltas) => {
        for (const listener of listeners) {
          listener.onDeltas(deltas);
        }
      });
      sub = {
        threadId,
        batcher,
        listeners,
        tailTurns: options.tailTurns,
        lastSeq: 0,
        initialized: false,
        latestSnapshot: null,
      };
      this.threadSubs.set(threadId, sub);
    }

    sub.listeners.add(callbacks);

    if (sub.initialized && sub.latestSnapshot) {
      callbacks.onInitialSnapshot(sub.latestSnapshot);
    } else if (isNew) {
      void this.resyncThread(threadId);
    }

    return () => {
      const current = this.threadSubs.get(threadId);
      if (!current) {
        return;
      }
      current.listeners.delete(callbacks);
      if (current.listeners.size === 0) {
        current.batcher.dispose();
        this.threadSubs.delete(threadId);
        if (this.connectionState === "connected" && this.socket?.readyState === WebSocket.OPEN) {
          void this.sendRpcOverOpenSocket("thread.unsubscribe", { threadId }).catch(
            () => undefined,
          );
        }
      }
    };
  }

  subscribeTopic(topic: string, listener: (payload: unknown) => void): () => void {
    let listeners = this.topicListeners.get(topic);
    if (!listeners) {
      listeners = new Set();
      this.topicListeners.set(topic, listeners);
    }
    listeners.add(listener);
    return () => {
      const current = this.topicListeners.get(topic);
      if (!current) {
        return;
      }
      current.delete(listener);
      if (current.size === 0) {
        this.topicListeners.delete(topic);
      }
    };
  }

  subscribePtyBinary(ptyId: string, listener: (bytes: Uint8Array) => void): () => void {
    let listeners = this.ptyBinaryListeners.get(ptyId);
    if (!listeners) {
      listeners = new Set();
      this.ptyBinaryListeners.set(ptyId, listeners);
    }
    listeners.add(listener);

    const early = this.earlyPtyBuffers.get(ptyId);
    if (early && early.length > 0) {
      this.earlyPtyBuffers.delete(ptyId);
      for (const chunk of early) {
        listener(chunk);
      }
    }

    return () => {
      const current = this.ptyBinaryListeners.get(ptyId);
      if (!current) {
        return;
      }
      current.delete(listener);
      if (current.size === 0) {
        this.ptyBinaryListeners.delete(ptyId);
      }
    };
  }

  sendPtyBinary(ptyId: string, payload: Uint8Array): boolean {
    if (this.connectionState !== "connected" || this.socket?.readyState !== WebSocket.OPEN) {
      return false;
    }
    const idBytes = new TextEncoder().encode(ptyId);
    if (idBytes.byteLength > 255) {
      return false;
    }
    const frame = new Uint8Array(2 + idBytes.byteLength + payload.byteLength);
    frame[0] = 1;
    frame[1] = idBytes.byteLength;
    frame.set(idBytes, 2);
    frame.set(payload, 2 + idBytes.byteLength);
    this.socket.send(frame.buffer);
    return true;
  }

  dispose(): void {
    this.disposed = true;
    this.connectionEpoch += 1;
    if (this.reconnectTimer !== null) {
      globalThis.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    for (const sub of this.threadSubs.values()) {
      sub.batcher.dispose();
    }
    this.threadSubs.clear();
    this.globalSubs.clear();
    this.topicListeners.clear();
    this.ptyBinaryListeners.clear();
    this.earlyPtyBuffers.clear();
    this.rejectAllPending(new Error("Daemon client disposed"));
    const sockets = new Set<WebSocket>();
    if (this.socket) {
      sockets.add(this.socket);
    }
    if (this.connectingSocket) {
      sockets.add(this.connectingSocket);
    }
    this.socket = null;
    this.connectingSocket = null;
    this.connectPromise = null;
    for (const ws of sockets) {
      try {
        ws.close();
      } catch {
        // Ignore close errors on already-closed or mock sockets.
      }
    }
    this.setState("disconnected");
  }

  private setState(next: DaemonConnectionState): void {
    if (this.connectionState === next) {
      return;
    }
    this.connectionState = next;
    for (const listener of this.stateListeners) {
      listener(next);
    }
  }

  private openAndAuthenticate(bootstrap: DaemonBootstrap): Promise<void> {
    this.setState("connecting");
    const epoch = this.connectionEpoch;
    return new Promise<void>((resolve, reject) => {
      let settled = false;
      const ws = new WebSocket(bootstrap.wsUrl);
      this.connectingSocket = ws;
      ws.binaryType = "arraybuffer";
      const clearConnecting = () => {
        if (this.connectingSocket === ws) {
          this.connectingSocket = null;
        }
      };
      const authTimeout = globalThis.setTimeout(() => {
        if (!settled) {
          settled = true;
          clearConnecting();
          ws.close();
          if (epoch === this.connectionEpoch && !this.disposed) {
            this.setState("disconnected");
          }
          reject(new Error("Timed out authenticating with KingsCode daemon"));
        }
      }, AUTH_TIMEOUT_MS);

      const failHandshake = (err: Error) => {
        if (settled) {
          return;
        }
        settled = true;
        clearConnecting();
        globalThis.clearTimeout(authTimeout);
        if (epoch === this.connectionEpoch && !this.disposed) {
          this.setState("disconnected");
        }
        reject(err);
      };

      ws.addEventListener("open", () => {
        if (epoch !== this.connectionEpoch || this.disposed) {
          failHandshake(new Error("KingsCode daemon connection reset"));
          ws.close();
          return;
        }
        const authFrame: ClientFrame = { type: "auth", token: bootstrap.token };
        ws.send(JSON.stringify(authFrame));
      });

      ws.addEventListener("message", (event) => {
        this.inboundFrameCount += 1;
        if (event.data instanceof ArrayBuffer) {
          const buf = new Uint8Array(event.data);
          if (buf.byteLength >= 2 && buf[0] === 1) {
            const idLen = buf[1] ?? 0;
            if (buf.byteLength >= 2 + idLen) {
              const ptyId = new TextDecoder().decode(buf.subarray(2, 2 + idLen));
              const payload = buf.subarray(2 + idLen);
              const listeners = this.ptyBinaryListeners.get(ptyId);
              if (listeners && listeners.size > 0) {
                for (const listener of listeners) {
                  listener(payload);
                }
              } else {
                const queued = this.earlyPtyBuffers.get(ptyId) ?? [];
                if (queued.length < 32) {
                  queued.push(payload);
                  this.earlyPtyBuffers.set(ptyId, queued);
                }
              }
            }
          }
          return;
        }
        if (typeof event.data !== "string") {
          return;
        }
        let frame: ServerFrame;
        try {
          frame = JSON.parse(event.data) as ServerFrame;
        } catch {
          return;
        }

        if (!settled) {
          if (frame.type === "auth_ok") {
            if (epoch !== this.connectionEpoch || this.disposed) {
              failHandshake(new Error("KingsCode daemon connection reset"));
              ws.close();
              return;
            }
            settled = true;
            clearConnecting();
            globalThis.clearTimeout(authTimeout);
            this.socket = ws;
            this.reconnectAttempt = 0;
            this.setState("connected");
            this.resubscribeAllAfterReconnect();
            resolve();
            return;
          }
          if (frame.type === "auth_err") {
            failHandshake(new Error(`Daemon authentication failed: ${frame.message}`));
            ws.close();
            return;
          }
          return;
        }

        this.handleServerFrame(frame);
      });

      ws.addEventListener("error", () => {
        failHandshake(new Error("WebSocket connection error to KingsCode daemon"));
      });

      ws.addEventListener("close", () => {
        if (!settled) {
          failHandshake(new Error("WebSocket closed before daemon authentication completed"));
          return;
        }
        if (epoch !== this.connectionEpoch) {
          return;
        }
        if (this.socket === ws) {
          this.socket = null;
          this.setState("disconnected");
          this.rejectAllPending(new Error("KingsCode daemon socket disconnected"));
          this.scheduleReconnect();
        }
      });
    });
  }

  private sendRpcOverOpenSocket<TResult>(
    method: string,
    params: unknown,
    timeoutMs: number = REQUEST_TIMEOUT_MS,
  ): Promise<TResult> {
    const ws = this.socket;
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`Cannot send RPC '${method}': socket not open`));
    }

    const id =
      typeof globalThis.crypto?.randomUUID === "function"
        ? globalThis.crypto.randomUUID()
        : `req-${Date.now()}-${Math.random().toString(16).slice(2)}`;

    return new Promise<TResult>((resolve, reject) => {
      const timeout = globalThis.setTimeout(() => {
        this.pendingRpcs.delete(id);
        reject(new DaemonRpcTimeoutError(method, timeoutMs));
      }, timeoutMs);

      this.pendingRpcs.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
        timeout,
      });

      const frame: ClientFrame = {
        type: "req",
        id,
        method,
        params: params as ClientFrame extends { params: infer P } ? P : never,
      };
      ws.send(JSON.stringify(frame));
    });
  }

  private handleServerFrame(frame: ServerFrame): void {
    switch (frame.type) {
      case "res": {
        const pending = this.pendingRpcs.get(frame.id);
        if (!pending) {
          return;
        }
        this.pendingRpcs.delete(frame.id);
        globalThis.clearTimeout(pending.timeout);
        if (frame.ok) {
          pending.resolve(frame.result ?? null);
        } else {
          pending.reject(
            frame.error ? new DaemonRpcError(frame.error) : new Error("Unknown daemon RPC error"),
          );
        }
        return;
      }

      case "event": {
        if (frame.topic === "threads") {
          for (const entry of this.globalSubs) {
            entry.callbacks.onEvent(frame.seq, frame.event);
          }
          return;
        }
        if (frame.topic.startsWith("thread:")) {
          const threadId = frame.topic.slice("thread:".length);
          const sub = this.threadSubs.get(threadId);
          if (!sub) {
            return;
          }
          if (frame.seq <= sub.lastSeq) {
            return;
          }
          sub.lastSeq = frame.seq;
          if (sub.latestSnapshot) {
            sub.latestSnapshot = {
              ...sub.latestSnapshot,
              events: [
                ...sub.latestSnapshot.events,
                {
                  threadId,
                  seq: frame.seq,
                  turnId: "turn_id" in frame.event ? frame.event.turn_id : null,
                  event: frame.event,
                  createdAtMs: Date.now(),
                },
              ],
              lastReplayedSeq: frame.seq,
            };
          }
          for (const listener of sub.listeners) {
            listener.onEvent(frame.seq, frame.event);
          }
        }
        return;
      }

      case "delta": {
        if (frame.topic.startsWith("thread:")) {
          const threadId = frame.topic.slice("thread:".length);
          const sub = this.threadSubs.get(threadId);
          sub?.batcher.push(frame.delta);
        }
        return;
      }

      case "topic_event": {
        const listeners = this.topicListeners.get(frame.topic);
        if (listeners) {
          for (const cb of listeners) {
            cb(frame.payload);
          }
        }
        return;
      }

      case "resync_required": {
        void this.resyncThread(frame.thread_id);
        return;
      }

      case "threads_resync_required": {
        this.resyncGlobalThreads();
        return;
      }

      case "auth_err": {
        this.socket?.close();
        return;
      }

      case "auth_ok":
        return;
    }
  }

  private async resyncThread(threadId: string): Promise<void> {
    const sub = this.threadSubs.get(threadId);
    if (!sub) {
      return;
    }

    try {
      await this.ensureConnected();
      const resuming = sub.initialized;
      const result = await this.sendRpcOverOpenSocket<ThreadSubscribeResult>("thread.subscribe", {
        threadId,
        afterSeq: resuming ? sub.lastSeq : 0,
        ...(!resuming && sub.tailTurns !== undefined ? { tailTurns: sub.tailTurns } : {}),
      });
      if (!this.threadSubs.has(threadId)) {
        return;
      }
      sub.lastSeq = Math.max(sub.lastSeq, result.lastReplayedSeq);
      sub.initialized = true;
      // A resumed replay holds only newer events; keep the earlier ones and the history window
      // for listeners that join later.
      const previous = sub.latestSnapshot;
      sub.latestSnapshot =
        resuming && previous
          ? {
              ...result,
              events: [...previous.events, ...result.events],
              historyStartTurnIndex: previous.historyStartTurnIndex ?? null,
            }
          : result;
      for (const listener of sub.listeners) {
        listener.onInitialSnapshot(result);
      }
    } catch (error) {
      const err = error instanceof Error ? error : new Error(String(error));
      for (const listener of sub.listeners) {
        listener.onError?.(err);
      }
    }
  }

  /** Re-subscribes to the `threads` stream and hands every global subscriber a fresh snapshot. */
  private resyncGlobalThreads(): void {
    if (this.globalSubs.size === 0) {
      return;
    }
    void this.sendRpcOverOpenSocket<ThreadsSubscribeResult>("threads.subscribe", {})
      .then((snapshot) => {
        for (const entry of this.globalSubs) {
          entry.callbacks.onInitialSnapshot(snapshot);
        }
      })
      .catch(() => undefined);
  }

  private resubscribeAllAfterReconnect(): void {
    this.resyncGlobalThreads();

    for (const threadId of this.threadSubs.keys()) {
      void this.resyncThread(threadId);
    }
  }

  private rejectAllPending(error: Error): void {
    for (const pending of this.pendingRpcs.values()) {
      globalThis.clearTimeout(pending.timeout);
      pending.reject(error);
    }
    this.pendingRpcs.clear();
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.reconnectTimer !== null) {
      return;
    }
    const epoch = this.connectionEpoch;
    const delayMs = Math.min(INITIAL_RECONNECT_MS * 2 ** this.reconnectAttempt, MAX_RECONNECT_MS);
    this.reconnectAttempt += 1;
    this.reconnectTimer = globalThis.setTimeout(() => {
      this.reconnectTimer = null;
      if (!this.disposed && epoch === this.connectionEpoch) {
        void this.ensureConnected().catch(() => {
          if (epoch === this.connectionEpoch) {
            this.scheduleReconnect();
          }
        });
      }
    }, delayMs);
  }
}

let singletonClient: KingsCodeDaemonClient | null = null;

/** Returns the process-wide `KingsCodeDaemonClient` singleton. */
export function getKingsCodeDaemonClient(): KingsCodeDaemonClient {
  if (!singletonClient) {
    singletonClient = new KingsCodeDaemonClient();
  }
  return singletonClient;
}

export type DaemonTypesCheck = {
  project: Project;
  thread: Thread;
  turn: Turn;
  event: ThreadEventRecord;
  inFlight: InFlightSnapshot;
  approval: PendingApproval;
};
