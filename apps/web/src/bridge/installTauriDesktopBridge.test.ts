import type { EventCallback } from "@tauri-apps/api/event";
import {
  AuthStandardClientScopes,
  type AdvertisedEndpoint,
  type DesktopServerExposureState,
  type DesktopSshEnvironmentBootstrap,
  EnvironmentId,
  PRIMARY_LOCAL_ENVIRONMENT_ID,
} from "@t3tools/contracts";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  createDaemonExposureBridge,
  createTauriPreviewForwardBridge,
  createTauriSshBridge,
  installWindowCloseShortcutGuard,
  isLocalPickFolderTarget,
  isWindowCloseShortcut,
} from "./installTauriDesktopBridge";

const { invokeMock, listenMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listenMock: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: invokeMock,
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: listenMock,
}));

describe("createTauriPreviewForwardBridge", () => {
  it("passes camelCase preview forward arguments to Tauri", async () => {
    invokeMock.mockReset().mockResolvedValue({ localPort: 41001 });
    const bridge = createTauriPreviewForwardBridge();
    const target = { alias: "devbox", hostname: "devbox.test", username: null, port: 22 };
    const proxy = {
      httpBaseUrl: "https://daemon.test/",
      bearerToken: "test-bearer",
      tunnelPath: "/api/preview-tunnel/test-tunnel",
    };
    await expect(bridge.openSshPreviewForward(target, 3000)).resolves.toEqual({ localPort: 41001 });
    await expect(bridge.openSshPreviewForward(target, 3000, "[::1]")).resolves.toEqual({
      localPort: 41001,
    });
    await bridge.closeSshPreviewForward(target, 41001);
    await expect(bridge.openPreviewTunnelProxy(proxy)).resolves.toEqual({ localPort: 41001 });
    await bridge.closePreviewTunnelProxy(41001);
    expect(invokeMock.mock.calls).toEqual([
      ["open_ssh_preview_forward", { target, remotePort: 3000 }],
      ["open_ssh_preview_forward", { target, remotePort: 3000, remoteHost: "[::1]" }],
      ["close_ssh_preview_forward", { target, localPort: 41001 }],
      ["open_preview_tunnel_proxy", proxy],
      ["close_preview_tunnel_proxy", { localPort: 41001 }],
    ]);
    invokeMock.mockReset();
  });
});

describe("createTauriSshBridge", () => {
  const target = { alias: "devbox", hostname: "devbox.example.test", username: null, port: 22 };
  const httpBaseUrl = "http://127.0.0.1:3201/";
  const bootstrap: DesktopSshEnvironmentBootstrap = {
    target,
    httpBaseUrl,
    wsBaseUrl: "ws://127.0.0.1:3201/ws",
    pairingToken: "pairing-code",
    remotePort: 3200,
    remoteServerKind: "managed",
  };
  const httpOptions = { credentials: "omit", redirect: "error", cache: "no-store" };

  afterEach(() => {
    invokeMock.mockReset();
    listenMock.mockReset();
    vi.unstubAllGlobals();
  });

  it("invokes the SSH commands with camelCase arguments and passes through a ready bootstrap", async () => {
    const bridge = createTauriSshBridge();
    const hosts = [{ ...target, source: "ssh-config" }];
    const reattached = { ...bootstrap, pairingToken: null };
    invokeMock
      .mockResolvedValueOnce(hosts)
      .mockResolvedValueOnce(target)
      .mockResolvedValueOnce(reattached)
      .mockResolvedValueOnce(bootstrap)
      .mockResolvedValueOnce(reattached)
      .mockResolvedValue(undefined);

    await expect(bridge.discoverSshHosts()).resolves.toEqual(hosts);
    await expect(bridge.resolveSshHost(target.alias)).resolves.toEqual(target);
    await expect(bridge.ensureSshEnvironment(target)).resolves.toEqual(reattached);
    await expect(bridge.ensureSshEnvironment(target, { issuePairingToken: true })).resolves.toEqual(
      bootstrap,
    );
    await expect(
      bridge.ensureSshEnvironment(target, { issuePairingToken: false }),
    ).resolves.toEqual(reattached);
    await bridge.disconnectSshEnvironment(target);
    await bridge.resolveSshPasswordPrompt("prompt-1", "answer");
    await bridge.resolveSshPasswordPrompt("prompt-2", null);

    expect(invokeMock.mock.calls).toEqual([
      ["discover_ssh_hosts", undefined],
      ["resolve_ssh_host", { alias: "devbox" }],
      ["ensure_ssh_environment", { target, options: undefined }],
      ["ensure_ssh_environment", { target, options: { issuePairingToken: true } }],
      ["ensure_ssh_environment", { target, options: { issuePairingToken: false } }],
      ["disconnect_ssh_environment", { target }],
      ["resolve_ssh_password_prompt", { requestId: "prompt-1", password: "answer" }],
      ["resolve_ssh_password_prompt", { requestId: "prompt-2", password: null }],
    ]);
  });

  it("rejects the bootstrap promise with the prompt cancellation message", async () => {
    invokeMock.mockResolvedValue({
      type: "ssh-password-prompt-cancelled",
      message: "SSH verification was cancelled.",
    });
    await expect(
      createTauriSshBridge().ensureSshEnvironment(target, { issuePairingToken: true }),
    ).rejects.toThrow("SSH verification was cancelled.");
  });

  it("preserves Rust error text for the SSH dialogs", async () => {
    invokeMock.mockRejectedValue("Could not resolve SSH host devbox.");
    await expect(createTauriSshBridge().resolveSshHost("devbox")).rejects.toThrow(
      "Could not resolve SSH host devbox.",
    );
  });

  it("fetches the forwarded description without cookies", async () => {
    const descriptor = {
      environmentId: "remote-environment",
      label: "Devbox",
      platform: { os: "linux", arch: "x64" },
      serverVersion: "0.1.0",
      capabilities: { repositoryIdentity: false },
    };
    const fetchMock = vi.fn().mockResolvedValue(Response.json(descriptor));
    vi.stubGlobal("fetch", fetchMock);

    await expect(
      createTauriSshBridge().fetchSshEnvironmentDescriptor(httpBaseUrl),
    ).resolves.toEqual(descriptor);
    expect(fetchMock).toHaveBeenCalledExactlyOnceWith(
      "http://127.0.0.1:3201/.well-known/t3/environment",
      { ...httpOptions, method: "GET" },
    );
  });

  it("exchanges the bootstrap code for a bearer token with the standard scopes", async () => {
    const scope = AuthStandardClientScopes.join(" ");
    const access = {
      access_token: "bearer-token",
      issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
      token_type: "Bearer",
      expires_in: 3600,
      scope,
    };
    const fetchMock = vi.fn().mockResolvedValue(Response.json(access));
    vi.stubGlobal("fetch", fetchMock);

    await expect(
      createTauriSshBridge().bootstrapSshBearerSession(httpBaseUrl, "pairing+code"),
    ).resolves.toEqual(access);
    expect(fetchMock).toHaveBeenCalledExactlyOnceWith("http://127.0.0.1:3201/oauth/token", {
      ...httpOptions,
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
        subject_token: "pairing+code",
        subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
        requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
        scope,
        client_device_type: "desktop",
      }),
    });
  });

  it("checks the remote session using its bearer token", async () => {
    const session = {
      authenticated: true,
      auth: {
        policy: "loopback-browser",
        bootstrapMethods: ["one-time-token"],
        sessionMethods: ["bearer-access-token"],
        sessionCookieName: "kingscode_session",
      },
      permissions: AuthStandardClientScopes,
    };
    const fetchMock = vi.fn().mockResolvedValue(Response.json(session));
    vi.stubGlobal("fetch", fetchMock);

    await expect(
      createTauriSshBridge().fetchSshSessionState(httpBaseUrl, "bearer-token"),
    ).resolves.toEqual(session);
    expect(fetchMock).toHaveBeenCalledExactlyOnceWith("http://127.0.0.1:3201/api/auth/session", {
      ...httpOptions,
      method: "GET",
      headers: { Authorization: "Bearer bearer-token" },
    });
  });

  it("preserves the HTTP status marker and response body on failure", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(new Response("bootstrap validation failed", { status: 500 })),
    );
    await expect(
      createTauriSshBridge().bootstrapSshBearerSession(httpBaseUrl, "pairing-code"),
    ).rejects.toThrow("[ssh_http:500] bootstrap validation failed");
  });

  it("sends credentials only to a loopback forward", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);
    await expect(
      createTauriSshBridge().bootstrapSshBearerSession("https://example.test", "pairing-code"),
    ).rejects.toThrow("forwarded loopback URL");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("forwards both prompt events and unlistens once, including when dismissed before registration", async () => {
    const bridge = createTauriSshBridge();
    const unlistenPrompt = vi.fn();
    const unlistenSettled = vi.fn();
    const registration = Promise.withResolvers<() => void>();
    const callbacks = new Map<string, EventCallback<unknown>>();
    listenMock.mockImplementation((eventName: string, handler: EventCallback<unknown>) => {
      callbacks.set(eventName, handler);
      return eventName.endsWith("-settled")
        ? registration.promise
        : Promise.resolve(unlistenPrompt);
    });
    const onPrompt = vi.fn();
    const onSettled = vi.fn();
    const stopPrompt = bridge.onSshPasswordPrompt(onPrompt);
    const stopSettled = bridge.onSshPasswordPromptSettled(onSettled);
    const prompt = {
      requestId: "prompt-1",
      destination: "devbox",
      username: null,
      prompt: "Password:",
      expiresAt: "2026-12-07T12:00:00Z",
    };
    const promptName = "kingscode://ssh-password-prompt";
    const settledName = "kingscode://ssh-password-prompt-settled";
    callbacks.get(promptName)?.({ event: promptName, id: 1, payload: prompt });
    callbacks.get(settledName)?.({ event: settledName, id: 2, payload: prompt.requestId });
    expect(onPrompt).toHaveBeenCalledExactlyOnceWith(prompt);
    expect(onSettled).toHaveBeenCalledExactlyOnceWith(prompt.requestId);

    stopPrompt();
    stopPrompt();
    stopSettled();
    callbacks.get(promptName)?.({ event: promptName, id: 1, payload: prompt });
    callbacks.get(settledName)?.({ event: settledName, id: 2, payload: prompt.requestId });
    registration.resolve(unlistenSettled);
    await registration.promise;
    expect(unlistenPrompt).toHaveBeenCalledTimes(1);
    expect(unlistenSettled).toHaveBeenCalledTimes(1);
    expect(onPrompt).toHaveBeenCalledTimes(1);
    expect(onSettled).toHaveBeenCalledTimes(1);
  });

  it("waits for the prompt listeners before starting SSH", async () => {
    const registration = Promise.withResolvers<() => void>();
    listenMock.mockReturnValue(registration.promise);
    invokeMock.mockResolvedValue(bootstrap);
    const bridge = createTauriSshBridge();
    const stop = bridge.onSshPasswordPrompt(vi.fn());

    const pending = bridge.ensureSshEnvironment(target);
    await Promise.resolve();
    expect(invokeMock).not.toHaveBeenCalled();
    registration.resolve(vi.fn());
    await expect(pending).resolves.toEqual(bootstrap);
    stop();
  });
});

describe("isLocalPickFolderTarget", () => {
  const localEnvId = EnvironmentId.make("11111111-1111-4111-8111-111111111111");
  const remoteEnvId = EnvironmentId.make("22222222-2222-4222-8222-222222222222");

  it("allows local targets and rejects remote environment ids", () => {
    expect(isLocalPickFolderTarget(undefined, localEnvId)).toBe(true);
    expect(isLocalPickFolderTarget(PRIMARY_LOCAL_ENVIRONMENT_ID, localEnvId)).toBe(true);
    expect(isLocalPickFolderTarget(localEnvId, localEnvId)).toBe(true);
    expect(isLocalPickFolderTarget(remoteEnvId, localEnvId)).toBe(false);
    expect(isLocalPickFolderTarget(remoteEnvId, null)).toBe(false);
  });
});

describe("installWindowCloseShortcutGuard", () => {
  it("prevents default on Cmd+W and Ctrl+W without blocking other shortcuts", () => {
    const listeners = new Map<string, Set<(event: KeyboardEvent) => void>>();
    const mockWindow = {
      addEventListener: (type: string, fn: EventListenerOrEventListenerObject) => {
        const set = listeners.get(type) ?? new Set();
        set.add(fn as (event: KeyboardEvent) => void);
        listeners.set(type, set);
      },
      removeEventListener: (type: string, fn: EventListenerOrEventListenerObject) => {
        listeners.get(type)?.delete(fn as (event: KeyboardEvent) => void);
      },
    };

    const dispose = installWindowCloseShortcutGuard(mockWindow);
    const dispatchKey = (init: Partial<KeyboardEvent>) => {
      const preventDefault = vi.fn();
      const event = {
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: "",
        preventDefault,
        ...init,
      } as unknown as KeyboardEvent;
      for (const fn of listeners.get("keydown") ?? []) {
        fn(event);
      }
      return preventDefault;
    };

    expect(
      isWindowCloseShortcut({
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        key: "w",
      }),
    ).toBe(true);
    expect(dispatchKey({ metaKey: true, key: "w" })).toHaveBeenCalledTimes(1);
    expect(dispatchKey({ ctrlKey: true, key: "W" })).toHaveBeenCalledTimes(1);
    expect(dispatchKey({ metaKey: true, shiftKey: true, key: "w" })).not.toHaveBeenCalled();
    expect(dispatchKey({ metaKey: true, altKey: true, key: "w" })).not.toHaveBeenCalled();
    expect(dispatchKey({ metaKey: true, key: "k" })).not.toHaveBeenCalled();
    expect(dispatchKey({ key: "w" })).not.toHaveBeenCalled();

    dispose();
    expect(dispatchKey({ metaKey: true, key: "w" })).not.toHaveBeenCalled();
  });
});

describe("createDaemonExposureBridge", () => {
  const sampleState: DesktopServerExposureState = {
    mode: "network-accessible",
    endpointUrl: "https://studio.tail1234.ts.net",
    advertisedHost: "studio.tail1234.ts.net",
    tailscaleServeEnabled: true,
    tailscaleServePort: 443,
  };

  const sampleEndpoints: readonly AdvertisedEndpoint[] = [
    {
      id: "desktop-loopback:51234",
      label: "This machine",
      provider: {
        id: "desktop-core",
        label: "Local daemon",
        kind: "core",
        isAddon: false,
      },
      httpBaseUrl: "http://127.0.0.1:51234",
      wsBaseUrl: "ws://127.0.0.1:51234",
      reachability: "loopback",
      compatibility: {
        hostedHttpsApp: "mixed-content-blocked",
        desktopApp: "compatible",
      },
      source: "desktop-core",
      status: "available",
    },
    {
      id: "tailscale-magicdns:https://studio.tail1234.ts.net",
      label: "Tailscale HTTPS",
      provider: {
        id: "tailscale",
        label: "Tailscale",
        kind: "private-network",
        isAddon: true,
      },
      httpBaseUrl: "https://studio.tail1234.ts.net",
      wsBaseUrl: "wss://studio.tail1234.ts.net",
      reachability: "private-network",
      compatibility: {
        hostedHttpsApp: "compatible",
        desktopApp: "compatible",
      },
      source: "desktop-addon",
      status: "available",
      isDefault: true,
    },
  ];

  it("forwards exposure.get_state, exposure.set_mode, exposure.set_tailscale_serve, and exposure.advertised_endpoints", async () => {
    const request = vi.fn(async <TResult>(method: string, _params?: unknown): Promise<TResult> => {
      if (method === "exposure.advertised_endpoints") {
        return { endpoints: sampleEndpoints } as TResult;
      }
      return sampleState as TResult;
    });
    const bridge = createDaemonExposureBridge(request);

    expect(await bridge.getServerExposureState()).toEqual(sampleState);
    expect(request).toHaveBeenCalledWith("exposure.get_state", {});

    expect(await bridge.setServerExposureMode("network-accessible")).toEqual(sampleState);
    expect(request).toHaveBeenCalledWith("exposure.set_mode", { mode: "network-accessible" });

    expect(await bridge.setTailscaleServeEnabled({ enabled: true, port: 8443 })).toEqual(
      sampleState,
    );
    expect(request).toHaveBeenCalledWith("exposure.set_tailscale_serve", {
      enabled: true,
      port: 8443,
    });

    expect(await bridge.setTailscaleServeEnabled({ enabled: false })).toEqual(sampleState);
    expect(request).toHaveBeenCalledWith("exposure.set_tailscale_serve", { enabled: false });

    expect(await bridge.getAdvertisedEndpoints()).toEqual(sampleEndpoints);
    expect(request).toHaveBeenCalledWith("exposure.advertised_endpoints", {});
  });

  it("propagates daemon RPC errors from exposure mutations", async () => {
    const request = vi.fn(async () => {
      throw new Error("Tailscale CLI was not found.");
    });
    const bridge = createDaemonExposureBridge(request);

    await expect(bridge.setTailscaleServeEnabled({ enabled: true })).rejects.toThrow(
      "Tailscale CLI was not found.",
    );
  });
});
