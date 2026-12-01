import {
  EnvironmentId,
  type DesktopPreviewOpenLinkEvent,
  type DesktopPreviewTabState,
} from "@t3tools/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

import {
  TAURI_PREVIEW_NEW_WINDOW_EVENT,
  TAURI_PREVIEW_STATE_EVENT,
  createTauriPreviewBridge,
  mapTauriPreviewStateToDesktopTabState,
  primeTauriPreviewTabInit,
  stepPreviewZoomFactor,
  type TauriPreviewNewWindowPayload,
  type TauriPreviewTabStatePayload,
} from "./tauriPreviewBridge";

function samplePayload(
  overrides: Partial<TauriPreviewTabStatePayload> = {},
): TauriPreviewTabStatePayload {
  return {
    tabId: "tab-1",
    status: "success",
    url: "http://localhost:5173/",
    title: "Vite App",
    errorCode: null,
    errorDescription: null,
    canGoBack: true,
    canGoForward: false,
    zoomFactor: 1,
    colorScheme: "dark",
    faviconDataUrl: "data:image/png;base64,abc",
    faviconPageUrl: "http://localhost:5173/",
    updatedAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

describe("stepPreviewZoomFactor", () => {
  it("steps cleanly up and down along PREVIEW_ZOOM_LEVELS and clamps at edges", () => {
    expect(stepPreviewZoomFactor(1.0, 1)).toBe(1.1);
    expect(stepPreviewZoomFactor(1.0, -1)).toBe(0.9);
    expect(stepPreviewZoomFactor(5.0, 1)).toBe(5.0);
    expect(stepPreviewZoomFactor(0.25, -1)).toBe(0.25);
    expect(stepPreviewZoomFactor(1.05, 1)).toBe(1.1);
    expect(stepPreviewZoomFactor(1.05, -1)).toBe(1.0);
  });
});

describe("mapTauriPreviewStateToDesktopTabState", () => {
  it("maps success, loading, idle, and loadFailed payloads with favicon", () => {
    const success = mapTauriPreviewStateToDesktopTabState(samplePayload());
    expect(success.webContentsId).toBe(1);
    expect(success.navStatus).toEqual({
      kind: "Success",
      url: "http://localhost:5173/",
      title: "Vite App",
    });
    expect(success.favicon).toEqual({
      dataUrl: "data:image/png;base64,abc",
      pageUrl: "http://localhost:5173/",
      capturedAt: 1_700_000_000_000,
    });
    expect(success.colorScheme).toBe("dark");

    const failed = mapTauriPreviewStateToDesktopTabState(
      samplePayload({
        status: "loadFailed",
        errorCode: -102,
        errorDescription: "Connection refused",
        faviconDataUrl: null,
        faviconPageUrl: null,
      }),
    );
    expect(failed.navStatus).toEqual({
      kind: "LoadFailed",
      url: "http://localhost:5173/",
      title: "Vite App",
      code: -102,
      description: "Connection refused",
    });
    expect(failed.favicon).toBeUndefined();

    const idle = mapTauriPreviewStateToDesktopTabState(
      samplePayload({ status: "idle", url: "", title: "" }),
    );
    expect(idle.navStatus).toEqual({ kind: "Idle" });
  });
});

describe("createTauriPreviewBridge", () => {
  it("invokes Tauri preview commands and forwards state and new-window events", async () => {
    const handlers = new Map<string, (event: { readonly payload: unknown }) => void>();
    const invoke = vi.fn(async (cmd: string, _args?: Record<string, unknown>) => {
      if (cmd === "preview_create_tab") {
        return samplePayload({ status: "loading", zoomFactor: 1.0 });
      }
      return undefined;
    });
    const listen = vi.fn(
      async <T>(event: string, handler: (e: { readonly payload: T }) => void) => {
        handlers.set(event, handler as (e: { readonly payload: unknown }) => void);
        return () => {
          handlers.delete(event);
        };
      },
    );

    const bridge = createTauriPreviewBridge({
      invoke: invoke as <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>,
      listen,
      isTauri: () => true,
    });

    const states: Array<{ tabId: string; state: DesktopPreviewTabState }> = [];
    const links: DesktopPreviewOpenLinkEvent[] = [];
    const unsubState = bridge.onStateChange((tabId, state) => states.push({ tabId, state }));
    const unsubLinks = bridge.onOpenLink((ev) => links.push(ev));

    primeTauriPreviewTabInit("tab-1", {
      url: "http://localhost:5173/",
      profileId: "work",
      bounds: { x: 10, y: 20, width: 640, height: 480 },
      visible: true,
    });
    await bridge.createTab("tab-1", { zoomFactor: 1.0, colorScheme: "dark" });

    expect(invoke).toHaveBeenCalledWith("preview_create_tab", {
      input: {
        tabId: "tab-1",
        url: "http://localhost:5173/",
        profileId: "work",
        zoomFactor: 1.0,
        colorScheme: "dark",
        bounds: { x: 10, y: 20, width: 640, height: 480 },
        visible: true,
      },
    });
    expect(states).toHaveLength(1);
    expect(states[0]?.state.navStatus.kind).toBe("Loading");

    // Incoming native event updates state and drives subsequent zoomIn.
    handlers.get(TAURI_PREVIEW_STATE_EVENT)?.({
      payload: samplePayload({ status: "success", zoomFactor: 1.0 }),
    });
    await bridge.zoomIn("tab-1");
    expect(invoke).toHaveBeenCalledWith("preview_set_zoom", {
      tabId: "tab-1",
      zoomFactor: 1.1,
    });

    await bridge.zoomOut("tab-1");
    expect(invoke).toHaveBeenCalledWith("preview_set_zoom", {
      tabId: "tab-1",
      zoomFactor: 1.0,
    });

    await bridge.navigate("tab-1", "http://localhost:3000/");
    await bridge.goBack("tab-1");
    await bridge.goForward("tab-1");
    await bridge.refresh("tab-1");
    await bridge.hardReload("tab-1");
    await bridge.stopLoading("tab-1");
    await bridge.setColorScheme("tab-1", "light");
    await bridge.openDevTools("tab-1");
    await bridge.clearCookies(EnvironmentId.make("kingscode-local"), "work");
    await bridge.clearCache(EnvironmentId.make("kingscode-local"), "work");

    expect(invoke).toHaveBeenCalledWith("preview_navigate", {
      tabId: "tab-1",
      url: "http://localhost:3000/",
    });
    expect(invoke).toHaveBeenCalledWith("preview_go_back", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_go_forward", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_reload", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_hard_reload", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_stop_loading", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_set_color_scheme", {
      tabId: "tab-1",
      colorScheme: "light",
    });
    expect(invoke).toHaveBeenCalledWith("preview_open_devtools", { tabId: "tab-1" });
    expect(invoke).toHaveBeenCalledWith("preview_clear_browsing_data", {
      input: { profileId: "work", kind: "cookies" },
    });
    expect(invoke).toHaveBeenCalledWith("preview_clear_browsing_data", {
      input: { profileId: "work", kind: "cache" },
    });

    const newWindowPayload: TauriPreviewNewWindowPayload = {
      tabId: "tab-1",
      url: "https://example.com/docs",
      background: false,
    };
    handlers.get(TAURI_PREVIEW_NEW_WINDOW_EVENT)?.({ payload: newWindowPayload });
    expect(links).toEqual([newWindowPayload]);

    await bridge.closeTab("tab-1");
    expect(invoke).toHaveBeenCalledWith("preview_close_tab", { tabId: "tab-1" });

    unsubState();
    unsubLinks();
  });
});
