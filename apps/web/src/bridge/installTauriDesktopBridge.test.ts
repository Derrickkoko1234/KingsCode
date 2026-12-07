import {
  type AdvertisedEndpoint,
  type DesktopServerExposureState,
  EnvironmentId,
  PRIMARY_LOCAL_ENVIRONMENT_ID,
} from "@t3tools/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

import {
  createDaemonExposureBridge,
  installWindowCloseShortcutGuard,
  isLocalPickFolderTarget,
  isWindowCloseShortcut,
} from "./installTauriDesktopBridge";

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
