import {
  PrimaryConnectionTarget,
  type PreparedConnection,
} from "@t3tools/client-runtime/connection";
import { RpcSessionFactory } from "@t3tools/client-runtime/rpc";
import {
  EnvironmentId,
  WS_METHODS,
  type DesktopBridge,
  type FilesystemBrowseResult,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import { HttpClient } from "effect/http";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vite-plus/test";

import {
  BROWSER_SESSION_SIGNED_OUT_MESSAGE,
  __resetServerAuthBootstrapForTests,
  capturePendingPairingTokenFromUrl,
  createBrowserAuthAwareFetch,
  logoutBrowserSession,
  notifyBrowserSessionLost,
  onBrowserSessionInvalidated,
  resolveInitialServerAuthGateState,
  submitServerAuthCredential,
  takePairingTokenFromUrl,
} from "../environments/primary";
import { __resetDesktopPrimaryAuthForTests } from "../environments/primary/desktopAuth";
import * as PrimaryEnvironmentHttpLayer from "../environments/primary/httpLayer";
import { __setPrimaryHttpRunnerForTests } from "../lib/runtime";
import { resolveRemoteOpenState } from "../remoteOpen";
import { isClientHostEnvironment } from "../state/clientHostEnvironment";
import {
  getKingsCodeBrowserDaemonMode,
  isKingsCodeBrowserMode,
  isKingsCodeDaemonActive,
  setKingsCodeBrowserDaemonMode,
  setKingsCodeDaemonBootstrap,
} from "@kingscode/client/daemonBootstrap";
import { DaemonAuthError } from "@kingscode/client/daemonClient";
import {
  createWebDaemonClient,
  fetchBrowserWebSocketTicket,
  getKingsCodeDaemonClient,
} from "./webDaemonClient";
import { createWebKingsCodeRpcSessionLayer } from "./webKingsCodeAdapter";
import { detectKingsCodeBrowserDaemonMode } from "./localEnvironmentIdentity";

type TestWindow = {
  location: URL;
  history: {
    state: unknown;
    replaceState: ReturnType<typeof vi.fn>;
  };
  addEventListener: ReturnType<typeof vi.fn>;
  removeEventListener: ReturnType<typeof vi.fn>;
  __TAURI_INTERNALS__?: Record<string, unknown>;
  desktopBridge?: DesktopBridge;
};

type WsListener = (event: unknown) => void;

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
  private readonly listeners = new Map<string, Set<WsListener>>();

  constructor(url: string) {
    this.url = url;
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type: string, listener: WsListener): void {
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
    if (this.readyState === FakeWebSocket.CLOSED) return;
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
    if (!set) return;
    for (const listener of set) {
      listener(event);
    }
  }
}

const ENV_ID = EnvironmentId.make("3f1c2a4e-8d5b-4c7a-9e2f-1b6d0a7c5e93");

const DAEMON_AUTH_DESCRIPTOR = {
  policy: "remote-reachable",
  bootstrapMethods: ["desktop-bootstrap", "one-time-token"],
  sessionMethods: ["bearer-access-token", "browser-session-cookie"],
  sessionCookieName: "kingscode_session",
  serverUpdateScope: "environment:maintain",
} as const;

function installBrowserWindow(
  url: string,
  extra: Partial<Pick<TestWindow, "__TAURI_INTERNALS__" | "desktopBridge">> = {},
): TestWindow {
  const testWindow: TestWindow = {
    location: new URL(url),
    history: {
      state: null,
      replaceState: vi.fn((data: unknown, _unused: string, nextUrl?: string) => {
        testWindow.history.state = data;
        if (nextUrl !== undefined) {
          testWindow.location = new URL(nextUrl, testWindow.location.href);
        }
      }),
    },
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    ...extra,
  };
  vi.stubGlobal("window", testWindow);
  vi.stubGlobal("document", { title: "KingsCode" });
  return testWindow;
}

async function flushMicrotasks(turns = 6): Promise<void> {
  for (let i = 0; i < turns; i += 1) {
    await Promise.resolve();
  }
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

describe("daemon-served browser mode", () => {
  beforeEach(() => {
    FakeWebSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeWebSocket);
    setKingsCodeDaemonBootstrap(null);
    setKingsCodeBrowserDaemonMode(null);
    getKingsCodeDaemonClient().resetConnection("test setup");
    __resetServerAuthBootstrapForTests();
    __resetDesktopPrimaryAuthForTests();
    __setPrimaryHttpRunnerForTests();
  });

  afterEach(() => {
    vi.useRealTimers();
    setKingsCodeDaemonBootstrap(null);
    setKingsCodeBrowserDaemonMode(null);
    getKingsCodeDaemonClient().resetConnection("test cleanup");
    __resetServerAuthBootstrapForTests();
    __resetDesktopPrimaryAuthForTests();
    __setPrimaryHttpRunnerForTests();
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  describe("browser-mode detection", () => {
    it("returns null inside Tauri without probing the origin", async () => {
      installBrowserWindow("http://127.0.0.1:5733/", { __TAURI_INTERNALS__: {} });
      const fetchMock = vi.fn();
      vi.stubGlobal("fetch", fetchMock);

      const detected = await detectKingsCodeBrowserDaemonMode();

      expect(detected).toBeNull();
      expect(isKingsCodeBrowserMode()).toBe(false);
      expect(isKingsCodeDaemonActive()).toBe(false);
      expect(fetchMock).not.toHaveBeenCalled();
    });

    it("returns null when a test or desktop daemon bootstrap is already active", async () => {
      installBrowserWindow("http://127.0.0.1:3773/");
      setKingsCodeDaemonBootstrap({
        httpUrl: "http://127.0.0.1:43123",
        wsUrl: "ws://127.0.0.1:43123/ws",
        token: "test-launch-token",
      });
      const fetchMock = vi.fn();
      vi.stubGlobal("fetch", fetchMock);

      const detected = await detectKingsCodeBrowserDaemonMode();

      expect(detected).toBeNull();
      expect(isKingsCodeBrowserMode()).toBe(false);
      expect(isKingsCodeDaemonActive()).toBe(true);
      expect(fetchMock).not.toHaveBeenCalled();
    });

    it("activates browser mode when credential-free /.well-known/t3/environment succeeds", async () => {
      installBrowserWindow("https://box.tailnet.ts.net/pair#token=secret");
      const fetchMock = vi.fn(async () =>
        jsonResponse({
          environmentId: ENV_ID,
          label: "Home Studio",
          platform: { os: "darwin", arch: "arm64", machine: "server" },
          serverVersion: "0.1.0",
          orchestrationProtocolVersion: 2,
          capabilities: { repositoryIdentity: false, connectionProbe: true, threadStop: true },
        }),
      );
      vi.stubGlobal("fetch", fetchMock);

      const detected = await detectKingsCodeBrowserDaemonMode();

      expect(detected).toEqual({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        environmentId: ENV_ID,
        label: "Home Studio",
      });
      expect(getKingsCodeBrowserDaemonMode()).toEqual(detected);
      expect(isKingsCodeBrowserMode()).toBe(true);
      expect(isKingsCodeDaemonActive()).toBe(true);
      expect(fetchMock).toHaveBeenCalledWith(
        "https://box.tailnet.ts.net/.well-known/t3/environment",
        expect.objectContaining({ credentials: "omit" }),
      );
    });

    it("derives ws:// for plain HTTP LAN origins and returns null when descriptor fails", async () => {
      installBrowserWindow("http://192.168.1.5:3773/");
      vi.stubGlobal(
        "fetch",
        vi.fn(async () => jsonResponse({ environmentId: ENV_ID, label: "LAN Box" })),
      );
      expect(await detectKingsCodeBrowserDaemonMode()).toMatchObject({
        httpUrl: "http://192.168.1.5:3773",
        wsUrl: "ws://192.168.1.5:3773/ws",
      });

      // Non-2xx response clears browser mode.
      vi.stubGlobal(
        "fetch",
        vi.fn(async () => new Response("Not Found", { status: 404 })),
      );
      expect(await detectKingsCodeBrowserDaemonMode()).toBeNull();
      expect(isKingsCodeBrowserMode()).toBe(false);
      expect(isKingsCodeDaemonActive()).toBe(false);

      // Network error also returns null.
      vi.stubGlobal(
        "fetch",
        vi.fn(async () => {
          throw new TypeError("Failed to fetch");
        }),
      );
      expect(await detectKingsCodeBrowserDaemonMode()).toBeNull();
      expect(isKingsCodeBrowserMode()).toBe(false);
    });
  });

  describe("token-fragment consumption and same-origin cookie auth", () => {
    it("strips #token= via history.replaceState before submitting POST /api/auth/browser-session with credentials: include", async () => {
      const testWindow = installBrowserWindow("https://box.tailnet.ts.net/pair#token=PAIR-1234");
      setKingsCodeBrowserDaemonMode({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        environmentId: ENV_ID,
        label: "Box",
      });

      // Early capture strips the URL fragment immediately before router/logging runs.
      expect(capturePendingPairingTokenFromUrl()).toBe("PAIR-1234");
      expect(testWindow.history.replaceState).toHaveBeenCalledTimes(1);
      expect(testWindow.location.href).toBe("https://box.tailnet.ts.net/pair");
      expect(testWindow.location.hash).toBe("");

      let authenticated = false;
      const seenRequests: Array<{
        readonly method: string;
        readonly url: string;
        readonly credentials: RequestCredentials;
        readonly authorization: string | null;
        readonly body: unknown;
      }> = [];
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const req = new Request(input, init);
        const rawBody = req.method === "POST" ? await req.clone().text() : "";
        seenRequests.push({
          method: req.method,
          url: req.url,
          credentials: req.credentials,
          authorization: req.headers.get("authorization"),
          body: rawBody ? (JSON.parse(rawBody) as unknown) : null,
        });
        if (req.url.endsWith("/api/auth/session")) {
          return jsonResponse(
            authenticated
              ? {
                  authenticated: true,
                  auth: DAEMON_AUTH_DESCRIPTOR,
                  scopes: ["orchestration:read", "orchestration:operate"],
                  permissions: ["orchestration:read", "orchestration:operate"],
                  sessionMethod: "browser-session-cookie",
                  sessionId: "sess-1",
                  expiresAt: "2027-01-01T00:00:00.000Z",
                }
              : { authenticated: false, auth: DAEMON_AUTH_DESCRIPTOR },
          );
        }
        if (req.url.endsWith("/api/auth/browser-session")) {
          authenticated = true;
          return jsonResponse({
            authenticated: true,
            scopes: ["orchestration:read", "orchestration:operate"],
            permissions: ["orchestration:read", "orchestration:operate"],
            sessionMethod: "browser-session-cookie",
            expiresAt: "2027-01-01T00:00:00.000Z",
          });
        }
        return new Response("Not found", { status: 404 });
      });
      vi.stubGlobal("fetch", fetchMock);

      // Build a fresh primary HTTP client bound to the test fetch + current browser origin.
      const { makeEnvironmentHttpApiClient } = await import("@t3tools/client-runtime/rpc");
      const { PrimaryEnvironmentHttpClient } = await import("../environments/primary/httpClient");
      __setPrimaryHttpRunnerForTests((effect) =>
        Effect.runPromise(
          Effect.gen(function* () {
            const client = yield* makeEnvironmentHttpApiClient("https://box.tailnet.ts.net/");
            return yield* effect.pipe(Effect.provideService(PrimaryEnvironmentHttpClient, client));
          }).pipe(Effect.provide(PrimaryEnvironmentHttpLayer.layerForCurrentOrigin())),
        ),
      );

      // Auth gate on /pair with captured token yields requires-auth so PairingRouteSurface submits it.
      const gate = await resolveInitialServerAuthGateState();
      expect(gate).toEqual({ status: "requires-auth", auth: DAEMON_AUTH_DESCRIPTOR });

      const token = takePairingTokenFromUrl();
      expect(token).toBe("PAIR-1234");
      await submitServerAuthCredential(token!);

      const browserSessionCall = seenRequests.find((entry) =>
        entry.url.endsWith("/api/auth/browser-session"),
      );
      expect(browserSessionCall).toEqual({
        method: "POST",
        url: "https://box.tailnet.ts.net/api/auth/browser-session",
        credentials: "include",
        authorization: null,
        body: { credential: "PAIR-1234" },
      });
      for (const req of seenRequests) {
        expect(req.credentials).toBe("include");
        expect(req.authorization).toBeNull();
      }
    });

    it("keeps desktop mode sending Bearer token without cookies", async () => {
      installBrowserWindow("http://127.0.0.1:43123/settings/access", {
        desktopBridge: {
          getLocalEnvironmentBearerToken: () => Promise.resolve(""),
        } as unknown as DesktopBridge,
      });
      setKingsCodeDaemonBootstrap({
        httpUrl: "http://127.0.0.1:43123",
        wsUrl: "ws://127.0.0.1:43123/ws",
        token: "desktop-launch-secret",
      });
      const fetchMock = vi.fn().mockResolvedValue(new Response(null, { status: 200 }));
      vi.stubGlobal("fetch", fetchMock);

      await Effect.runPromise(
        HttpClient.get("http://127.0.0.1:43123/api/auth/session").pipe(
          Effect.provide(PrimaryEnvironmentHttpLayer.layerForCurrentOrigin()),
        ),
      );

      const req = new Request(fetchMock.mock.calls[0]?.[0], fetchMock.mock.calls[0]?.[1]);
      expect(req.credentials).toBe("omit");
      expect(req.headers.get("authorization")).toBe("Bearer desktop-launch-secret");
    });
  });

  describe("WebSocket ticket provider", () => {
    it("fetches a fresh single-use RPC ticket per connect and reconnect without caching", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
      installBrowserWindow("https://box.tailnet.ts.net/");
      setKingsCodeBrowserDaemonMode({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        environmentId: ENV_ID,
        label: "Box",
      });

      let ticketCounter = 0;
      const ticketRequests: Array<{
        readonly url: string;
        readonly method: string;
        readonly credentials: RequestCredentials;
        readonly authorization: string | null;
      }> = [];
      vi.stubGlobal(
        "fetch",
        vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
          const req = new Request(input, init);
          ticketRequests.push({
            url: req.url,
            method: req.method,
            credentials: req.credentials,
            authorization: req.headers.get("authorization"),
          });
          ticketCounter += 1;
          return {
            ok: true,
            status: 200,
            json: async () => ({
              ticket: `ws-ticket-${ticketCounter}`,
              expiresAt: "2027-01-01T00:00:30.000Z",
            }),
          } as Response;
        }),
      );

      const client = createWebDaemonClient();

      // First connect mints ticket #1.
      const firstConnect = client.ensureConnected();
      await flushMicrotasks();
      expect(FakeWebSocket.instances).toHaveLength(1);
      const ws1 = FakeWebSocket.instances[0]!;
      expect(ws1.url).toBe("wss://box.tailnet.ts.net/ws");
      ws1.emitOpen();
      expect(JSON.parse(String(ws1.sent[0]))).toEqual({ type: "auth", token: "ws-ticket-1" });
      ws1.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
      await firstConnect;

      // Drop socket -> automatic reconnect must mint a brand-new ticket #2, never reusing ticket #1.
      ws1.emitClose();
      await vi.advanceTimersByTimeAsync(250);
      await flushMicrotasks();

      expect(FakeWebSocket.instances).toHaveLength(2);
      const ws2 = FakeWebSocket.instances[1]!;
      ws2.emitOpen();
      expect(JSON.parse(String(ws2.sent[0]))).toEqual({ type: "auth", token: "ws-ticket-2" });
      ws2.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
      await flushMicrotasks();

      expect(ticketRequests).toEqual([
        {
          url: "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
          method: "POST",
          credentials: "include",
          authorization: null,
        },
        {
          url: "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
          method: "POST",
          credentials: "include",
          authorization: null,
        },
      ]);

      client.dispose();
    });

    it("throws DaemonAuthError and stops reconnecting when the ticket endpoint returns 401", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
      installBrowserWindow("https://box.tailnet.ts.net/");
      setKingsCodeBrowserDaemonMode({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        environmentId: ENV_ID,
        label: "Box",
      });

      let ticketCalls = 0;
      vi.stubGlobal(
        "fetch",
        vi.fn(async () => {
          ticketCalls += 1;
          if (ticketCalls === 1) {
            return {
              ok: true,
              status: 200,
              json: async () => ({
                ticket: "ws-ticket-initial",
                expiresAt: "2027-01-01T00:00:30.000Z",
              }),
            } as Response;
          }
          return {
            ok: false,
            status: 401,
            json: async () => ({
              _tag: "EnvironmentAuthInvalidError",
              code: "auth_invalid",
              reason: "invalid_credential",
            }),
          } as Response;
        }),
      );

      await expect(fetchBrowserWebSocketTicket("https://box.tailnet.ts.net")).resolves.toBe(
        "ws-ticket-initial",
      );
      await expect(fetchBrowserWebSocketTicket("https://box.tailnet.ts.net")).rejects.toThrow(
        DaemonAuthError,
      );

      // Reconnect attempt hitting 401 notifies auth error listeners and stops the reconnect timer.
      ticketCalls = 0;
      const client = createWebDaemonClient();
      const authErrors: Array<DaemonAuthError> = [];
      client.onAuthError((err) => authErrors.push(err));

      const firstConnect = client.ensureConnected();
      await flushMicrotasks();
      const ws1 = FakeWebSocket.instances[0]!;
      ws1.emitOpen();
      ws1.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
      await firstConnect;

      // Drop connection; reconnect fetches ticket and receives 401.
      ws1.emitClose();
      await vi.advanceTimersByTimeAsync(250);
      await flushMicrotasks();
      expect(authErrors).toHaveLength(1);
      expect(ticketCalls).toBe(2);

      // Advancing further timers must NOT keep looping ticket requests.
      await vi.advanceTimersByTimeAsync(10_000);
      await flushMicrotasks();
      expect(ticketCalls).toBe(2);
      expect(FakeWebSocket.instances).toHaveLength(1);

      client.dispose();
    });
  });

  describe("session loss (401 / WS auth_err) and logout", () => {
    async function establishAuthenticatedBrowserSession(input: {
      authenticated: () => boolean;
    }): Promise<void> {
      installBrowserWindow("https://box.tailnet.ts.net/");
      setKingsCodeBrowserDaemonMode({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        environmentId: ENV_ID,
        label: "Box",
      });

      const { makeEnvironmentHttpApiClient } = await import("@t3tools/client-runtime/rpc");
      const { PrimaryEnvironmentHttpClient } = await import("../environments/primary/httpClient");
      vi.stubGlobal(
        "fetch",
        vi.fn(async (reqInput: RequestInfo | URL, init?: RequestInit) => {
          const req = new Request(reqInput, init);
          if (req.url.endsWith("/api/auth/session")) {
            return jsonResponse(
              input.authenticated()
                ? {
                    authenticated: true,
                    auth: DAEMON_AUTH_DESCRIPTOR,
                    scopes: ["orchestration:read"],
                    permissions: ["orchestration:read"],
                    sessionMethod: "browser-session-cookie",
                    sessionId: "sess-1",
                    expiresAt: "2027-01-01T00:00:00.000Z",
                  }
                : { authenticated: false, auth: DAEMON_AUTH_DESCRIPTOR },
            );
          }
          if (req.url.endsWith("/api/auth/logout")) {
            return jsonResponse({ ok: true });
          }
          return new Response("Not found", { status: 404 });
        }),
      );
      __setPrimaryHttpRunnerForTests((effect) =>
        Effect.runPromise(
          Effect.gen(function* () {
            const client = yield* makeEnvironmentHttpApiClient("https://box.tailnet.ts.net/");
            return yield* effect.pipe(Effect.provideService(PrimaryEnvironmentHttpClient, client));
          }).pipe(Effect.provide(PrimaryEnvironmentHttpLayer.layerForCurrentOrigin())),
        ),
      );

      await expect(resolveInitialServerAuthGateState()).resolves.toEqual({
        status: "authenticated",
      });
    }

    it("transitions to pairing state with signed-out message on HTTP 401 auth_invalid", async () => {
      let authenticated = true;
      await establishAuthenticatedBrowserSession({ authenticated: () => authenticated });

      const invalidated = vi.fn();
      onBrowserSessionInvalidated(invalidated);

      const guardedFetch = createBrowserAuthAwareFetch(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/auth/browser-session")) {
          return jsonResponse(
            {
              _tag: "EnvironmentAuthInvalidError",
              code: "auth_invalid",
              reason: "invalid_credential",
            },
            401,
          );
        }
        return jsonResponse(
          {
            _tag: "EnvironmentAuthInvalidError",
            code: "auth_invalid",
            reason: "invalid_credential",
          },
          401,
        );
      });

      // A 401 on /api/auth/browser-session is a pairing failure, not session loss.
      await guardedFetch("https://box.tailnet.ts.net/api/auth/browser-session", { method: "POST" });
      expect(invalidated).not.toHaveBeenCalled();

      // A 401 auth_invalid on a regular daemon endpoint invalidates the browser session.
      authenticated = false;
      await guardedFetch("https://box.tailnet.ts.net/api/auth/pairing-token", { method: "POST" });
      expect(invalidated).toHaveBeenCalledTimes(1);

      await expect(resolveInitialServerAuthGateState()).resolves.toEqual({
        status: "requires-auth",
        auth: DAEMON_AUTH_DESCRIPTOR,
        errorMessage: BROWSER_SESSION_SIGNED_OUT_MESSAGE,
      });
    });

    it("stops reconnecting on mid-session WS auth_err and transitions to pairing state", async () => {
      vi.useFakeTimers();
      let authenticated = true;
      await establishAuthenticatedBrowserSession({ authenticated: () => authenticated });

      const invalidated = vi.fn();
      onBrowserSessionInvalidated(invalidated);

      const client = createWebDaemonClient(async () => ({
        httpUrl: "https://box.tailnet.ts.net",
        wsUrl: "wss://box.tailnet.ts.net/ws",
        token: "ws-ticket-live",
      }));
      client.onAuthError(() => {
        notifyBrowserSessionLost();
      });

      const connectPromise = client.ensureConnected();
      await flushMicrotasks();
      const ws = FakeWebSocket.instances[0]!;
      ws.emitOpen();
      ws.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
      await connectPromise;

      // Server kicks this browser session with auth_err.
      authenticated = false;
      ws.emitMessage(JSON.stringify({ type: "auth_err", message: "Session revoked" }));
      expect(invalidated).toHaveBeenCalledTimes(1);
      expect(client.getState()).toBe("disconnected");

      // No reconnect timer is scheduled.
      await vi.advanceTimersByTimeAsync(10_000);
      expect(FakeWebSocket.instances).toHaveLength(1);

      await expect(resolveInitialServerAuthGateState()).resolves.toEqual({
        status: "requires-auth",
        auth: DAEMON_AUTH_DESCRIPTOR,
        errorMessage: BROWSER_SESSION_SIGNED_OUT_MESSAGE,
      });

      client.dispose();
    });

    it("POSTs /api/auth/logout with credentials: include and returns to pairing without an error banner", async () => {
      let authenticated = true;
      await establishAuthenticatedBrowserSession({ authenticated: () => authenticated });

      const logoutRequests: Array<{
        readonly url: string;
        readonly method: string;
        readonly credentials: RequestCredentials;
        readonly authorization: string | null;
      }> = [];
      const baseFetch = globalThis.fetch;
      vi.stubGlobal(
        "fetch",
        vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
          const req = new Request(input, init);
          if (req.url.endsWith("/api/auth/logout")) {
            logoutRequests.push({
              url: req.url,
              method: req.method,
              credentials: req.credentials,
              authorization: req.headers.get("authorization"),
            });
            authenticated = false;
            return jsonResponse({ ok: true });
          }
          return baseFetch(input, init);
        }),
      );

      const invalidated = vi.fn();
      onBrowserSessionInvalidated(invalidated);

      await logoutBrowserSession();

      expect(logoutRequests).toEqual([
        {
          url: "https://box.tailnet.ts.net/api/auth/logout",
          method: "POST",
          credentials: "include",
          authorization: null,
        },
      ]);
      expect(invalidated).toHaveBeenCalledTimes(1);

      await expect(resolveInitialServerAuthGateState()).resolves.toEqual({
        status: "requires-auth",
        auth: DAEMON_AUTH_DESCRIPTOR,
      });
    });
  });

  describe("local-only feature gating in browser mode", () => {
    it("treats the daemon as remote to the browser even on loopback and blocks shellOpenInEditor while allowing filesystemBrowse", async () => {
      installBrowserWindow("http://127.0.0.1:3773/");
      const connectBrowserClient = vi.spyOn(getKingsCodeDaemonClient(), "ensureConnected");
      onTestFinished(() => {
        connectBrowserClient.mockRestore();
      });
      setKingsCodeBrowserDaemonMode({
        httpUrl: "http://127.0.0.1:3773",
        wsUrl: "ws://127.0.0.1:3773/ws",
        environmentId: ENV_ID,
        label: "Loopback Daemon",
      });

      const target = new PrimaryConnectionTarget({
        environmentId: ENV_ID,
        label: "Loopback Daemon",
        httpBaseUrl: "http://127.0.0.1:3773",
        wsBaseUrl: "ws://127.0.0.1:3773/ws",
      });

      expect(isClientHostEnvironment(ENV_ID, null, target, false, true)).toBe(false);
      expect(
        resolveRemoteOpenState({
          target,
          routes: [],
          remoteOpenTargets: undefined,
          isDesktopRenderer: false,
          hostEnvironmentId: null,
          isBrowserDaemonMode: true,
        }),
      ).toEqual({ mode: "remote-unavailable" });

      // Mock WS ticket + daemon RPCs on the primary browser connection.
      vi.stubGlobal(
        "fetch",
        vi.fn(async () =>
          jsonResponse({ ticket: "ws-ticket-browse", expiresAt: "2027-01-01T00:00:30.000Z" }),
        ),
      );
      class AutoRespondWs extends FakeWebSocket {
        constructor(url: string) {
          super(url);
          queueMicrotask(() => {
            if (this.readyState === FakeWebSocket.CLOSED) return;
            this.emitOpen();
          });
        }
        override send(data: string | ArrayBufferLike): void {
          super.send(data);
          if (typeof data !== "string") return;
          const frame = JSON.parse(data) as {
            type: string;
            id?: string;
            method?: string;
            token?: string;
          };
          if (frame.type === "auth") {
            queueMicrotask(() => {
              this.emitMessage(JSON.stringify({ type: "auth_ok", protocolVersion: 1 }));
            });
            return;
          }
          if (frame.type === "req" && frame.id) {
            const id = frame.id;
            const resultByMethod: Record<string, unknown> = {
              "system.info": {
                appName: "KingsCode",
                version: "0.1.0",
                protocolVersion: 1,
                environmentId: ENV_ID,
                os: "linux",
                arch: "x86_64",
                dataDir: "/home/dev/.kingscode",
              },
              "system.env_health": {
                loginShell: "/bin/bash",
                fromCache: false,
                refreshedAtMs: 1_700_000_000_000,
                git: {
                  name: "git",
                  command: "git",
                  found: true,
                  path: "/usr/bin/git",
                  version: "2.40.0",
                  meetsMinimum: true,
                  error: null,
                },
                node: {
                  name: "node",
                  command: "node",
                  found: true,
                  path: "/usr/bin/node",
                  version: "22.0.0",
                  meetsMinimum: true,
                  error: null,
                },
                gh: {
                  name: "gh",
                  command: "gh",
                  found: true,
                  path: "/usr/bin/gh",
                  version: "2.0.0",
                  meetsMinimum: true,
                  error: null,
                },
                claude: {
                  name: "claude",
                  command: "claude",
                  found: true,
                  path: "/usr/bin/claude",
                  version: "1.0.0",
                  meetsMinimum: true,
                  error: null,
                },
                anthropicApiKeySet: false,
                anthropicBaseUrl: null,
                warnings: [],
                claudeSettingsSources: [],
                acpAgents: [],
                configuredAgents: [],
              },
              "system.settings_get": {
                settings: {
                  defaultAgentId: "claude-code",
                  worktreesDir: null,
                  acpAgents: [],
                },
              },
              "system.ui_settings_get": { settings: {} },
              "system.keybindings_get": { rules: [] },
              "agent.probe_all": { agents: [] },
              "agent.install.list": { installs: [] },
              "agent.list_skills": { agents: [] },
              "project.list": { projects: [] },
              "git.project_identities": { identities: [] },
              "threads.subscribe": { projects: [], threads: [] },
              "filesystem.browse": {
                parentPath: "/home/dev",
                entries: [{ name: "repo", fullPath: "/home/dev/repo" }],
              } satisfies FilesystemBrowseResult,
            };
            queueMicrotask(() => {
              this.emitMessage(
                JSON.stringify({
                  type: "res",
                  id,
                  ok: true,
                  result: resultByMethod[frame.method ?? ""] ?? {},
                }),
              );
            });
          }
        }
      }
      vi.stubGlobal("WebSocket", AutoRespondWs);

      const prepared: PreparedConnection = {
        environmentId: ENV_ID,
        label: "Loopback Daemon",
        httpBaseUrl: "http://127.0.0.1:3773",
        socketUrl: "ws://127.0.0.1:3773/ws?clientLabel=Browser",
        httpAuthorization: null,
        target,
      };

      const outcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const factory = yield* RpcSessionFactory;
            const session = yield* factory.connect(prepared);
            const browsed = yield* session.client[WS_METHODS.filesystemBrowse]({
              partialPath: "/home/dev",
            });
            const openEditorExit = yield* Effect.exit(
              session.client[WS_METHODS.shellOpenInEditor]({
                cwd: "/home/dev/repo",
                editor: "vscode",
              }),
            );
            return { browsed, openEditorExit };
          }).pipe(Effect.provide(createWebKingsCodeRpcSessionLayer())),
        ),
      );

      expect(outcome.browsed).toEqual({
        parentPath: "/home/dev",
        entries: [{ name: "repo", fullPath: "/home/dev/repo" }],
      });
      expect(Exit.isFailure(outcome.openEditorExit)).toBe(true);
      expect(connectBrowserClient).toHaveBeenCalled();
    });
  });
});
