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

import type { EnvironmentId } from "@t3tools/contracts";

import { getKingsCodeBrowserDaemonMode, getKingsCodeDaemonBootstrap } from "./daemonBootstrap.ts";
import { DeltaBatcher } from "./deltaBatcher.ts";

const INITIAL_RECONNECT_MS = 250;
const MAX_RECONNECT_MS = 5_000;
const AUTH_TIMEOUT_MS = 5_000;
/**
 * Requests never time out on their own: a daemon busy enough to make one slow is usually still
 * working on it, and failing it only loses the work. The latency reporter lets callers surface
 * slow requests while they are still pending.
 *
 * A request fails only when the connection is gone. Browsers cannot send WebSocket ping frames,
 * so the client sends a cheap `system.ping` RPC and treats 15s without any inbound frame as a
 * dropped connection.
 */
const PING_INTERVAL_MS = 5_000;
const PING_TIMEOUT_MS = 15_000;

export type DaemonConnectionState = "disconnected" | "connecting" | "connected";

export class DaemonAuthError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "DaemonAuthError";
  }
}

export class DaemonRpcError extends Error {
  readonly code: string;

  constructor(error: RpcError) {
    super(error.message);
    this.name = "DaemonRpcError";
    this.code = error.code;
  }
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
}

interface JoiningThreadListener {
  readonly callbacks: ThreadSubscriptionCallbacks;
  readonly tailTurns: number | undefined;
  readonly bufferedEvents: Array<{ readonly seq: number; readonly event: DurableEvent }>;
  baseSeq: number;
  inFlight: boolean;
  active: boolean;
}

interface ActiveThreadSubscription {
  readonly threadId: string;
  readonly batcher: DeltaBatcher;
  readonly listeners: Set<ThreadSubscriptionCallbacks>;
  /**
   * Late-joining listeners awaiting a fresh replay while the subscription is already live.
   * Held only for the single replay RPC so the client never retains or copies a growing event
   * log across the subscription's lifetime.
   */
  readonly joiningListeners: Set<JoiningThreadListener>;
  /** Turns of content the first subscribe replays; undefined replays the whole thread. */
  readonly tailTurns: number | undefined;
  lastSeq: number;
  initialized: boolean;
}

export interface ThreadSubscriptionOptions {
  /** Replay only the newest this many turns' content; older turns come from `thread.history_page`. */
  readonly tailTurns?: number;
  /**
   * When joining an already-initialized subscription, skip a fresh initial replay and only
   * receive subsequent live events and deltas.
   */
  readonly liveOnlyIfInitialized?: boolean;
}

interface GlobalSubscriptionEntry {
  readonly callbacks: GlobalThreadsCallbacks;
}

/** Supplies the daemon URLs and the token sent in the first `auth` frame on each connection. */
export type DaemonBootstrapProvider = () =>
  | DaemonBootstrap
  | null
  | Promise<DaemonBootstrap | null>;

/** Observes when RPCs enter and leave the pending queue. Callbacks must not throw. */
export interface DaemonRequestLatencyReporter {
  readonly trackRpcRequestSent: (requestId: string, method: string) => void;
  readonly acknowledgeRpcRequest: (requestId: string) => void;
}

/** Optional host integrations for the daemon connection. */
export interface DaemonClientOptions {
  /** Receives the existing request lifecycle notifications when supplied. */
  readonly latencyReporter?: DaemonRequestLatencyReporter;
  /** Set to false when the host owns reconnection and requests must fail on a closed socket. */
  readonly reconnectOnRequest?: boolean;
  /**
   * Mints a fresh RPC ticket per connection for the default daemon-served browser target.
   * Reject with `DaemonAuthError` when the session is unauthorized to stop reconnecting.
   */
  readonly getWebSocketTicket?: (httpBaseUrl: string) => Promise<string>;
}

/**
 * Default daemon bootstrap provider: returns the in-memory launch-token bootstrap synchronously
 * for desktop/test-bootstrap sessions, or mints a fresh single-use WebSocket ticket per connect
 * in daemon-served browser mode.
 */
function resolveDefaultDaemonBootstrap(
  getWebSocketTicket: DaemonClientOptions["getWebSocketTicket"],
): DaemonBootstrap | null | Promise<DaemonBootstrap> {
  const localBootstrap = getKingsCodeDaemonBootstrap();
  if (localBootstrap !== null) {
    return localBootstrap;
  }
  const browserMode = getKingsCodeBrowserDaemonMode();
  if (browserMode === null || getWebSocketTicket === undefined) {
    return null;
  }
  return getWebSocketTicket(browserMode.httpUrl).then((ticket) => ({
    httpUrl: browserMode.httpUrl,
    wsUrl: browserMode.wsUrl,
    token: ticket,
  }));
}

function isPromiseLike<T>(value: T | Promise<T>): value is Promise<T> {
  return (
    typeof value === "object" &&
    value !== null &&
    "then" in value &&
    typeof (value as PromiseLike<T>).then === "function"
  );
}

export class KingsCodeDaemonClient {
  private readonly getBootstrap: DaemonBootstrapProvider;
  private readonly latencyReporter: DaemonRequestLatencyReporter | undefined;
  private socket: WebSocket | null = null;
  private connectingSocket: WebSocket | null = null;
  private connectPromise: Promise<void> | null = null;
  private connectionState: DaemonConnectionState = "disconnected";
  private readonly stateListeners = new Set<(state: DaemonConnectionState) => void>();
  private readonly authErrorListeners = new Set<(error: DaemonAuthError) => void>();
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
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private authTimeout: ReturnType<typeof setTimeout> | null = null;
  private lastInboundAtMs = 0;
  private pingCounter = 0;
  private disposed = false;
  private readonly reconnectOnRequest: boolean;

  constructor(getBootstrap?: DaemonBootstrapProvider, options: DaemonClientOptions = {}) {
    const { getWebSocketTicket, latencyReporter, reconnectOnRequest = true } = options;
    this.getBootstrap = getBootstrap ?? (() => resolveDefaultDaemonBootstrap(getWebSocketTicket));
    this.latencyReporter = latencyReporter;
    this.reconnectOnRequest = reconnectOnRequest;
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

  onAuthError(listener: (error: DaemonAuthError) => void): () => void {
    this.authErrorListeners.add(listener);
    return () => {
      this.authErrorListeners.delete(listener);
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

    let bootstrapOrPromise: DaemonBootstrap | null | Promise<DaemonBootstrap | null>;
    try {
      bootstrapOrPromise = this.getBootstrap();
    } catch (error) {
      if (error instanceof DaemonAuthError) {
        this.notifyAuthError(error);
      }
      throw error;
    }

    if (!isPromiseLike(bootstrapOrPromise)) {
      if (!bootstrapOrPromise) {
        throw new Error("KingsCode daemon bootstrap is unavailable");
      }

      const promise = this.openAndAuthenticate(bootstrapOrPromise).finally(() => {
        if (this.connectPromise === promise) {
          this.connectPromise = null;
        }
      });
      this.connectPromise = promise;
      return promise;
    }

    const epoch = this.connectionEpoch;
    this.setState("connecting");
    const promise = bootstrapOrPromise
      .then(
        (bootstrap) => {
          if (this.disposed || epoch !== this.connectionEpoch) {
            throw new Error("KingsCode daemon connection reset");
          }
          if (!bootstrap) {
            this.setState("disconnected");
            throw new Error("KingsCode daemon bootstrap is unavailable");
          }
          return this.openAndAuthenticate(bootstrap);
        },
        (error: unknown) => {
          if (epoch === this.connectionEpoch && !this.disposed) {
            if (error instanceof DaemonAuthError) {
              this.notifyAuthError(error);
            }
            this.setState("disconnected");
          }
          throw error;
        },
      )
      .finally(() => {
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
    this.stopHeartbeat();
    this.clearAuthTimeout();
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

  async request<TResult>(method: string, params: unknown = {}): Promise<TResult> {
    if (this.reconnectOnRequest) await this.ensureConnected();
    else if (this.connectionState !== "connected" || this.socket?.readyState !== WebSocket.OPEN) {
      throw new Error("The machine is disconnected.");
    }
    return this.sendRpcOverOpenSocket<TResult>(method, params);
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
        joiningListeners: new Set(),
        tailTurns: options.tailTurns,
        lastSeq: 0,
        initialized: false,
      };
      this.threadSubs.set(threadId, sub);
    }

    let joining: JoiningThreadListener | null = null;
    if (sub.initialized) {
      if (options.liveOnlyIfInitialized) {
        sub.listeners.add(callbacks);
      } else {
        joining = {
          callbacks,
          tailTurns: options.tailTurns,
          bufferedEvents: [],
          baseSeq: sub.lastSeq,
          inFlight: false,
          active: true,
        };
        sub.joiningListeners.add(joining);
        void this.hydrateLateJoiner(sub, joining);
      }
    } else {
      sub.listeners.add(callbacks);
      if (isNew) {
        void this.resyncThread(threadId);
      }
    }

    return () => {
      const current = this.threadSubs.get(threadId);
      if (!current) {
        return;
      }
      if (joining) {
        joining.active = false;
        joining.bufferedEvents.length = 0;
        current.joiningListeners.delete(joining);
      }
      current.listeners.delete(callbacks);
      this.cleanupThreadSubIfEmpty(threadId, current);
    };
  }

  private cleanupThreadSubIfEmpty(threadId: string, sub: ActiveThreadSubscription): void {
    if (this.threadSubs.get(threadId) !== sub) {
      return;
    }
    if (sub.listeners.size === 0 && sub.joiningListeners.size === 0) {
      sub.batcher.dispose();
      this.threadSubs.delete(threadId);
      if (this.connectionState === "connected" && this.socket?.readyState === WebSocket.OPEN) {
        void this.sendRpcOverOpenSocket("thread.unsubscribe", { threadId }).catch(() => undefined);
      }
    }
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
    this.stopHeartbeat();
    this.clearAuthTimeout();
    if (this.reconnectTimer !== null) {
      globalThis.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    for (const sub of this.threadSubs.values()) {
      sub.batcher.dispose();
      for (const joining of sub.joiningListeners) {
        joining.active = false;
        joining.bufferedEvents.length = 0;
      }
      sub.joiningListeners.clear();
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
    this.stateListeners.clear();
    this.authErrorListeners.clear();
  }

  private clearAuthTimeout(): void {
    if (this.authTimeout !== null) {
      globalThis.clearTimeout(this.authTimeout);
      this.authTimeout = null;
    }
  }

  private notifyAuthError(error: DaemonAuthError): void {
    for (const listener of this.authErrorListeners) {
      listener(error);
    }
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
      this.clearAuthTimeout();
      const authTimeout = globalThis.setTimeout(() => {
        if (this.authTimeout === authTimeout) {
          this.authTimeout = null;
        }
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
      this.authTimeout = authTimeout;

      const failHandshake = (err: Error) => {
        if (settled) {
          return;
        }
        settled = true;
        clearConnecting();
        if (this.authTimeout === authTimeout) {
          this.authTimeout = null;
        }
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
        this.lastInboundAtMs = Date.now();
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
            if (this.authTimeout === authTimeout) {
              this.authTimeout = null;
            }
            globalThis.clearTimeout(authTimeout);
            this.socket = ws;
            this.reconnectAttempt = 0;
            this.setState("connected");
            this.startHeartbeat(ws);
            this.resubscribeAllAfterReconnect();
            resolve();
            return;
          }
          if (frame.type === "auth_err") {
            const authError = new DaemonAuthError(
              frame.message
                ? `Daemon authentication failed: ${frame.message}`
                : "Daemon authentication failed",
            );
            this.notifyAuthError(authError);
            failHandshake(authError);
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
          this.dropConnection(ws, new Error("KingsCode daemon socket disconnected"));
        }
      });
    });
  }

  private sendRpcOverOpenSocket<TResult>(method: string, params: unknown): Promise<TResult> {
    const ws = this.socket;
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`Cannot send RPC '${method}': socket not open`));
    }

    const id =
      typeof globalThis.crypto?.randomUUID === "function"
        ? globalThis.crypto.randomUUID()
        : `req-${Date.now()}-${Math.random().toString(16).slice(2)}`;

    this.latencyReporter?.trackRpcRequestSent(id, method);

    return new Promise<TResult>((resolve, reject) => {
      this.pendingRpcs.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
      });

      const frame: ClientFrame = {
        type: "req",
        id,
        method,
        params: params as ClientFrame extends { params: infer P } ? P : never,
      };
      try {
        ws.send(JSON.stringify(frame));
      } catch (error) {
        this.pendingRpcs.delete(id);
        this.latencyReporter?.acknowledgeRpcRequest(id);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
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
        this.latencyReporter?.acknowledgeRpcRequest(frame.id);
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
          for (const listener of sub.listeners) {
            listener.onEvent(frame.seq, frame.event);
          }
          for (const joining of sub.joiningListeners) {
            joining.bufferedEvents.push({ seq: frame.seq, event: frame.event });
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
        const authError = new DaemonAuthError(
          frame.message
            ? `Daemon authentication failed: ${frame.message}`
            : "Daemon authentication failed",
        );
        if (this.reconnectTimer !== null) {
          globalThis.clearTimeout(this.reconnectTimer);
          this.reconnectTimer = null;
        }
        this.stopHeartbeat();
        const ws = this.socket;
        this.socket = null;
        // Notify auth listeners before transitioning to "disconnected" so callers distinguish
        // session revocation from a transient socket drop and stop reconnecting.
        this.notifyAuthError(authError);
        this.setState("disconnected");
        this.rejectAllPending(authError);
        try {
          ws?.close();
        } catch {
          // Ignore close errors on already-closed or mock sockets.
        }
        return;
      }

      case "auth_ok":
        return;
    }
  }

  private async hydrateLateJoiner(
    sub: ActiveThreadSubscription,
    joining: JoiningThreadListener,
  ): Promise<void> {
    if (!joining.active || this.threadSubs.get(sub.threadId) !== sub) {
      sub.joiningListeners.delete(joining);
      this.cleanupThreadSubIfEmpty(sub.threadId, sub);
      return;
    }
    const attemptEpoch = this.connectionEpoch;
    let attemptSocket: WebSocket | null = null;
    joining.inFlight = true;
    try {
      await this.ensureConnected();
      if (!joining.active || this.threadSubs.get(sub.threadId) !== sub) {
        sub.joiningListeners.delete(joining);
        this.cleanupThreadSubIfEmpty(sub.threadId, sub);
        return;
      }
      attemptSocket = this.socket;
      const gapBaseSeq = joining.baseSeq;
      const result = await this.sendRpcOverOpenSocket<ThreadSubscribeResult>("thread.subscribe", {
        threadId: sub.threadId,
        afterSeq: 0,
        ...(joining.tailTurns !== undefined ? { tailTurns: joining.tailTurns } : {}),
      });
      joining.inFlight = false;
      sub.joiningListeners.delete(joining);
      if (!joining.active || this.threadSubs.get(sub.threadId) !== sub) {
        joining.bufferedEvents.length = 0;
        this.cleanupThreadSubIfEmpty(sub.threadId, sub);
        return;
      }
      // `thread.subscribe` replaces the daemon's live forwarder at `result.lastReplayedSeq`;
      // forward any gap events to existing listeners that have not already received them live.
      const alreadyDeliveredToExisting = new Set(
        joining.bufferedEvents.map((buffered) => buffered.seq),
      );
      if (result.lastReplayedSeq > gapBaseSeq) {
        for (const record of result.events) {
          if (record.seq > gapBaseSeq && !alreadyDeliveredToExisting.has(record.seq)) {
            if (record.seq > sub.lastSeq) {
              sub.lastSeq = record.seq;
            }
            for (const existingListener of sub.listeners) {
              existingListener.onEvent(record.seq, record.event);
            }
            for (const otherJoining of sub.joiningListeners) {
              if (!otherJoining.bufferedEvents.some((buffered) => buffered.seq === record.seq)) {
                otherJoining.bufferedEvents.push({ seq: record.seq, event: record.event });
              }
            }
          }
        }
        sub.lastSeq = Math.max(sub.lastSeq, result.lastReplayedSeq);
      }
      joining.callbacks.onInitialSnapshot(result);
      const deliveredBufferedSeqs = new Set<number>();
      for (const buffered of joining.bufferedEvents) {
        if (buffered.seq > result.lastReplayedSeq && !deliveredBufferedSeqs.has(buffered.seq)) {
          deliveredBufferedSeqs.add(buffered.seq);
          joining.callbacks.onEvent(buffered.seq, buffered.event);
        }
      }
      joining.bufferedEvents.length = 0;
      if (joining.active && this.threadSubs.get(sub.threadId) === sub) {
        sub.listeners.add(joining.callbacks);
      } else {
        this.cleanupThreadSubIfEmpty(sub.threadId, sub);
      }
    } catch (error) {
      joining.inFlight = false;
      joining.bufferedEvents.length = 0;
      if (!joining.active || this.threadSubs.get(sub.threadId) !== sub) {
        sub.joiningListeners.delete(joining);
        this.cleanupThreadSubIfEmpty(sub.threadId, sub);
        return;
      }
      if (!(error instanceof DaemonRpcError) && !this.disposed) {
        // Keep the late joiner registered across transport drops so reconnect retries hydration.
        if (
          this.connectionState === "connected" &&
          this.socket?.readyState === WebSocket.OPEN &&
          (this.connectionEpoch !== attemptEpoch || this.socket !== attemptSocket)
        ) {
          joining.baseSeq = sub.lastSeq;
          void this.hydrateLateJoiner(sub, joining);
        }
        return;
      }
      sub.joiningListeners.delete(joining);
      this.cleanupThreadSubIfEmpty(sub.threadId, sub);
      const err = error instanceof Error ? error : new Error(String(error));
      joining.callbacks.onError?.(err);
    }
  }

  private async resyncThread(threadId: string): Promise<void> {
    const sub = this.threadSubs.get(threadId);
    if (!sub) {
      return;
    }

    try {
      await this.ensureConnected();
      if (this.threadSubs.get(threadId) !== sub) {
        return;
      }
      const resuming = sub.initialized;
      const result = await this.sendRpcOverOpenSocket<ThreadSubscribeResult>("thread.subscribe", {
        threadId,
        afterSeq: resuming ? sub.lastSeq : 0,
        ...(!resuming && sub.tailTurns !== undefined ? { tailTurns: sub.tailTurns } : {}),
      });
      if (this.threadSubs.get(threadId) !== sub) {
        return;
      }
      sub.lastSeq = Math.max(sub.lastSeq, result.lastReplayedSeq);
      sub.initialized = true;
      for (const listener of sub.listeners) {
        listener.onInitialSnapshot(result);
      }
    } catch (error) {
      if (this.threadSubs.get(threadId) !== sub) {
        return;
      }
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

    for (const [threadId, sub] of this.threadSubs) {
      if (sub.listeners.size > 0) {
        void this.resyncThread(threadId);
      }
      for (const joining of sub.joiningListeners) {
        if (!joining.inFlight) {
          joining.baseSeq = sub.lastSeq;
          void this.hydrateLateJoiner(sub, joining);
        }
      }
    }
  }

  private rejectAllPending(error: Error): void {
    for (const [id, pending] of this.pendingRpcs) {
      this.latencyReporter?.acknowledgeRpcRequest(id);
      pending.reject(error);
    }
    this.pendingRpcs.clear();
  }

  /**
   * The daemon stopped answering: drop the socket, fail everything waiting on it, and let the
   * reconnect loop open a fresh one. Setting `socket` to null first makes the later `close`
   * event a no-op, so this never runs twice for one socket.
   */
  private dropConnection(ws: WebSocket, reason: Error): void {
    if (this.socket !== ws) {
      return;
    }
    this.socket = null;
    this.stopHeartbeat();
    this.setState("disconnected");
    this.rejectAllPending(reason);
    this.scheduleReconnect();
    try {
      ws.close();
    } catch {
      // Ignore close errors on already-closed or mock sockets.
    }
  }

  private startHeartbeat(ws: WebSocket): void {
    this.stopHeartbeat();
    this.lastInboundAtMs = Date.now();
    this.heartbeatTimer = globalThis.setInterval(() => {
      if (this.socket !== ws || ws.readyState !== WebSocket.OPEN) {
        this.stopHeartbeat();
        return;
      }
      if (Date.now() - this.lastInboundAtMs >= PING_TIMEOUT_MS) {
        this.dropConnection(
          ws,
          new Error(
            `KingsCode daemon stopped responding for ${Math.round(PING_TIMEOUT_MS / 1000)}s`,
          ),
        );
        return;
      }
      this.sendPing(ws);
    }, PING_INTERVAL_MS);
  }

  private stopHeartbeat(): void {
    if (this.heartbeatTimer !== null) {
      globalThis.clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  private sendPing(ws: WebSocket): void {
    this.pingCounter += 1;
    const frame: ClientFrame = {
      type: "req",
      id: `ping-${this.pingCounter}`,
      method: "system.ping",
      params: null,
    };
    try {
      ws.send(JSON.stringify(frame));
    } catch {
      // A failed send is followed by the socket's close event, which drops the connection.
    }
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
        void this.ensureConnected().catch((error: unknown) => {
          if (error instanceof DaemonAuthError) {
            return;
          }
          if (epoch === this.connectionEpoch) {
            this.scheduleReconnect();
          }
        });
      }
    }, delayMs);
  }
}

const environmentClients = new Map<EnvironmentId, KingsCodeDaemonClient>();

/** Registers an authenticated session and returns its scoped cleanup. */
export function registerKingsCodeDaemonClient(
  environmentId: EnvironmentId,
  client: KingsCodeDaemonClient,
): () => void {
  environmentClients.set(environmentId, client);
  return () => {
    if (environmentClients.get(environmentId) === client) environmentClients.delete(environmentId);
  };
}

/** Dispatches a daemon-only RPC through the selected environment's authenticated session. */
export async function requestKingsCodeEnvironment<TResult>(
  environmentId: EnvironmentId,
  method: string,
  params: unknown,
): Promise<TResult> {
  const client = environmentClients.get(environmentId);
  if (!client) throw new Error("The selected KingsCode environment is disconnected.");
  return client.request<TResult>(method, params);
}

export type DaemonTypesCheck = {
  project: Project;
  thread: Thread;
  turn: Turn;
  event: ThreadEventRecord;
  inFlight: InFlightSnapshot;
  approval: PendingApproval;
};
