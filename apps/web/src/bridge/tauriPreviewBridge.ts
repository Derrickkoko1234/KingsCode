/**
 * Tauri implementation of `DesktopPreviewBridge` backed by native child webviews
 * (`apps/desktop/src-tauri/src/preview.rs`).
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  DEFAULT_PREVIEW_ZOOM_FACTOR,
  PREVIEW_ZOOM_LEVELS,
  type DesktopPreviewBridge,
  type DesktopPreviewColorScheme,
  type DesktopPreviewNavStatus,
  type DesktopPreviewOpenLinkEvent,
  type DesktopPreviewTabState,
  type EnvironmentId,
  type PreviewAnnotationElementTarget,
  type PreviewAnnotationSubmissionResult,
} from "@t3tools/contracts";

import { randomUUID } from "~/lib/utils";

import { isTauriRuntime } from "./tauriNative";

export const TAURI_PREVIEW_STATE_EVENT = "kingscode://preview-state";
export const TAURI_PREVIEW_NEW_WINDOW_EVENT = "kingscode://preview-new-window";

export interface TauriPreviewBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface TauriPreviewTabInitOptions {
  readonly url?: string | null;
  readonly profileId?: string;
  readonly bounds?: TauriPreviewBounds | null;
  readonly visible?: boolean;
}

export interface TauriPreviewTabStatePayload {
  readonly tabId: string;
  readonly status: "idle" | "loading" | "success" | "loadFailed";
  readonly url: string;
  readonly title: string;
  readonly errorCode: number | null;
  readonly errorDescription: string | null;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
  readonly zoomFactor: number;
  readonly colorScheme: string;
  readonly faviconDataUrl: string | null;
  readonly faviconPageUrl: string | null;
  readonly updatedAtMs: number;
}

export interface TauriPreviewNewWindowPayload {
  readonly tabId: string;
  readonly url: string;
  readonly background: boolean;
}

export interface TauriPreviewPickedElementRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface TauriPreviewPickedElementPayload {
  readonly pageUrl: string;
  readonly pageTitle: string | null;
  readonly tagName: string;
  readonly selector: string | null;
  readonly htmlPreview: string;
  readonly styles: string;
  readonly rect: TauriPreviewPickedElementRect;
  readonly pickedAtMs: number;
}

interface TauriPreviewBridgeDeps {
  readonly invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  readonly listen?: <T>(
    event: string,
    handler: (event: { readonly payload: T }) => void,
  ) => Promise<UnlistenFn>;
  readonly isTauri?: () => boolean;
}

const primedTabInitByTabId = new Map<string, TauriPreviewTabInitOptions>();

/**
 * Registers native creation hints (`url`, `profileId`, initial `bounds` and `visible`) so the
 * subsequent `previewBridge.createTab(tabId, defaults)` call from `acquireDesktopTab` creates
 * the native child webview with the right data store and URL immediately.
 */
export function primeTauriPreviewTabInit(tabId: string, options: TauriPreviewTabInitOptions): void {
  primedTabInitByTabId.set(tabId, options);
}

/** Moves and resizes a Tauri preview child webview in window-content logical pixels. */
export async function setTauriPreviewBounds(
  tabId: string,
  bounds: TauriPreviewBounds,
  invokeFn: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> = tauriInvoke,
): Promise<void> {
  if (!isTauriRuntime() && invokeFn === tauriInvoke) return;
  await invokeFn<void>("preview_set_bounds", {
    input: {
      tabId,
      x: bounds.x,
      y: bounds.y,
      width: Math.max(1, bounds.width),
      height: Math.max(1, bounds.height),
    },
  });
}

/** Shows or hides a Tauri preview child webview. */
export async function setTauriPreviewVisible(
  tabId: string,
  visible: boolean,
  invokeFn: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> = tauriInvoke,
): Promise<void> {
  if (!isTauriRuntime() && invokeFn === tauriInvoke) return;
  await invokeFn<void>("preview_set_visible", { tabId, visible });
}

/** Focuses a Tauri preview child webview so keyboard input reaches the page. */
export async function focusTauriPreviewTab(
  tabId: string,
  invokeFn: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> = tauriInvoke,
): Promise<void> {
  if (!isTauriRuntime() && invokeFn === tauriInvoke) return;
  await invokeFn<void>("preview_focus", { tabId });
}

/** Clears all preview browsing data (cookies + cache) for a browser profile in Tauri. */
export async function clearTauriPreviewProfileData(
  profileId?: string,
  invokeFn: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> = tauriInvoke,
): Promise<void> {
  if (!isTauriRuntime() && invokeFn === tauriInvoke) return;
  await invokeFn<void>("preview_clear_browsing_data", {
    input: {
      ...(profileId ? { profileId } : {}),
      kind: "all",
    },
  });
}

function normalizeColorScheme(raw: string): DesktopPreviewColorScheme {
  if (raw === "light" || raw === "dark") return raw;
  return "system";
}

/** Steps a preview zoom factor up or down along `PREVIEW_ZOOM_LEVELS`. */
export function stepPreviewZoomFactor(current: number, direction: -1 | 1): number {
  const safeCurrent =
    Number.isFinite(current) && current > 0 ? current : DEFAULT_PREVIEW_ZOOM_FACTOR;
  if (direction > 0) {
    for (const level of PREVIEW_ZOOM_LEVELS) {
      if (level > safeCurrent + 1e-6) return level;
    }
    return PREVIEW_ZOOM_LEVELS[PREVIEW_ZOOM_LEVELS.length - 1] ?? 5.0;
  }
  for (let index = PREVIEW_ZOOM_LEVELS.length - 1; index >= 0; index -= 1) {
    const level = PREVIEW_ZOOM_LEVELS[index]!;
    if (level < safeCurrent - 1e-6) return level;
  }
  return PREVIEW_ZOOM_LEVELS[0] ?? 0.25;
}

/** Converts a Rust `PreviewTabStatePayload` event into the UI's `DesktopPreviewTabState`. */
export function mapTauriPreviewStateToDesktopTabState(
  payload: TauriPreviewTabStatePayload,
): DesktopPreviewTabState {
  let navStatus: DesktopPreviewNavStatus;
  switch (payload.status) {
    case "loading":
      navStatus = { kind: "Loading", url: payload.url, title: payload.title };
      break;
    case "success":
      navStatus = { kind: "Success", url: payload.url, title: payload.title };
      break;
    case "loadFailed":
      navStatus = {
        kind: "LoadFailed",
        url: payload.url,
        title: payload.title,
        code: payload.errorCode ?? -1,
        description: payload.errorDescription ?? "Page failed to load.",
      };
      break;
    default:
      navStatus = { kind: "Idle" };
      break;
  }

  const updatedAtMs = Number.isFinite(payload.updatedAtMs) ? payload.updatedAtMs : Date.now();
  const favicon =
    payload.faviconDataUrl && payload.faviconPageUrl
      ? {
          dataUrl: payload.faviconDataUrl,
          pageUrl: payload.faviconPageUrl,
          capturedAt: updatedAtMs,
        }
      : undefined;

  return {
    tabId: payload.tabId,
    // Non-null sentinel so PreviewView enables tab actions (`hasWebContents === true`).
    webContentsId: 1,
    navStatus,
    canGoBack: payload.canGoBack,
    canGoForward: payload.canGoForward,
    zoomFactor:
      Number.isFinite(payload.zoomFactor) && payload.zoomFactor > 0
        ? payload.zoomFactor
        : DEFAULT_PREVIEW_ZOOM_FACTOR,
    pictureInPicture: false,
    colorScheme: normalizeColorScheme(payload.colorScheme),
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    ...(favicon ? { favicon } : {}),
    updatedAt: new Date(updatedAtMs).toISOString(),
  };
}

function finiteOrZero(value: number): number {
  return Number.isFinite(value) ? value : 0;
}

/**
 * Converts a Rust `PreviewPickedElementPayload` from `preview_pick_element` into the
 * `PreviewAnnotationSubmissionResult` shape expected by `PreviewView`.
 */
export function mapTauriPickedElementToSubmissionResult(
  payload: TauriPreviewPickedElementPayload,
  id: string = randomUUID(),
): PreviewAnnotationSubmissionResult | null {
  const pageUrl = payload.pageUrl.trim();
  const tagName = payload.tagName.trim().toLowerCase();
  if (pageUrl.length === 0 || tagName.length === 0) {
    return null;
  }

  const pageTitle = payload.pageTitle?.trim() || null;
  const selector = payload.selector?.trim() || null;
  const pickedAtMs = Number.isFinite(payload.pickedAtMs) ? payload.pickedAtMs : Date.now();
  const pickedAt = new Date(pickedAtMs).toISOString();

  const target: PreviewAnnotationElementTarget = {
    id: `${id}:el:0`,
    element: {
      pageUrl,
      pageTitle,
      tagName,
      selector,
      htmlPreview: payload.htmlPreview,
      componentName: null,
      source: null,
      stack: [],
      styles: payload.styles,
      pickedAt,
    },
    rect: {
      x: finiteOrZero(payload.rect.x),
      y: finiteOrZero(payload.rect.y),
      width: Math.max(0, finiteOrZero(payload.rect.width)),
      height: Math.max(0, finiteOrZero(payload.rect.height)),
    },
  };

  return {
    annotation: {
      id,
      pageUrl,
      pageTitle,
      comment: "",
      elements: [target],
      regions: [],
      strokes: [],
      styleChanges: [],
      screenshot: null,
      createdAt: pickedAt,
    },
    submission: "attach",
  };
}

function noopUnsubscribe(): () => void {
  return () => undefined;
}

async function noopAsync(): Promise<void> {}

/** Creates a Tauri-backed `DesktopPreviewBridge`. */
export function createTauriPreviewBridge(deps: TauriPreviewBridgeDeps = {}): DesktopPreviewBridge {
  const invokeFn = deps.invoke ?? tauriInvoke;
  const listenFn = deps.listen ?? tauriListen;
  const checkTauri = deps.isTauri ?? isTauriRuntime;

  const stateListeners = new Set<(tabId: string, state: DesktopPreviewTabState) => void>();
  const openLinkListeners = new Set<(event: DesktopPreviewOpenLinkEvent) => void>();
  const tabStates = new Map<string, DesktopPreviewTabState>();

  let stateListenerStarted = false;
  let newWindowListenerStarted = false;

  const publishState = (payload: TauriPreviewTabStatePayload) => {
    const mapped = mapTauriPreviewStateToDesktopTabState(payload);
    tabStates.set(mapped.tabId, mapped);
    for (const listener of stateListeners) {
      listener(mapped.tabId, mapped);
    }
  };

  const ensureStateEventSubscription = () => {
    if (stateListenerStarted || !checkTauri()) return;
    stateListenerStarted = true;
    void listenFn<TauriPreviewTabStatePayload>(TAURI_PREVIEW_STATE_EVENT, (event) => {
      if (!event.payload || typeof event.payload.tabId !== "string") return;
      publishState(event.payload);
    }).catch(() => {
      stateListenerStarted = false;
    });
  };

  const ensureNewWindowEventSubscription = () => {
    if (newWindowListenerStarted || !checkTauri()) return;
    newWindowListenerStarted = true;
    void listenFn<TauriPreviewNewWindowPayload>(TAURI_PREVIEW_NEW_WINDOW_EVENT, (event) => {
      const payload = event.payload;
      if (!payload || typeof payload.tabId !== "string" || typeof payload.url !== "string") return;
      const openEvent: DesktopPreviewOpenLinkEvent = {
        tabId: payload.tabId,
        url: payload.url,
        background: Boolean(payload.background),
      };
      for (const listener of openLinkListeners) {
        listener(openEvent);
      }
    }).catch(() => {
      newWindowListenerStarted = false;
    });
  };

  const setZoom = async (tabId: string, zoomFactor: number): Promise<void> => {
    if (!checkTauri()) return;
    await invokeFn<void>("preview_set_zoom", { tabId, zoomFactor });
    const existing = tabStates.get(tabId);
    if (existing) {
      tabStates.set(tabId, { ...existing, zoomFactor });
    }
  };

  const clearBrowsingData = async (
    _environmentId: EnvironmentId,
    profileId: string | undefined,
    kind: "cookies" | "cache",
  ): Promise<void> => {
    if (!checkTauri()) return;
    await invokeFn<void>("preview_clear_browsing_data", {
      input: {
        ...(profileId ? { profileId } : {}),
        kind,
      },
    });
  };

  return {
    setForwardedShortcuts: noopAsync,

    createTab: async (tabId, defaults) => {
      if (!checkTauri()) return;
      ensureStateEventSubscription();
      ensureNewWindowEventSubscription();
      const primed = primedTabInitByTabId.get(tabId);
      primedTabInitByTabId.delete(tabId);
      const payload = await invokeFn<TauriPreviewTabStatePayload>("preview_create_tab", {
        input: {
          tabId,
          ...(primed?.url ? { url: primed.url } : {}),
          ...(primed?.profileId ? { profileId: primed.profileId } : {}),
          ...(defaults?.zoomFactor !== undefined ? { zoomFactor: defaults.zoomFactor } : {}),
          ...(defaults?.colorScheme !== undefined ? { colorScheme: defaults.colorScheme } : {}),
          ...(primed?.bounds ? { bounds: primed.bounds } : {}),
          ...(primed?.visible !== undefined ? { visible: primed.visible } : {}),
        },
      });
      if (payload && typeof payload.tabId === "string") {
        publishState(payload);
      }
    },

    closeTab: async (tabId) => {
      primedTabInitByTabId.delete(tabId);
      tabStates.delete(tabId);
      if (!checkTauri()) return;
      await invokeFn<void>("preview_close_tab", { tabId });
    },

    registerWebview: noopAsync,

    navigate: async (tabId, url) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_navigate", { tabId, url });
    },

    goBack: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_go_back", { tabId });
    },

    goForward: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_go_forward", { tabId });
    },

    refresh: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_reload", { tabId });
    },

    stopLoading: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_stop_loading", { tabId });
    },

    zoomIn: async (tabId) => {
      const current = tabStates.get(tabId)?.zoomFactor ?? DEFAULT_PREVIEW_ZOOM_FACTOR;
      await setZoom(tabId, stepPreviewZoomFactor(current, 1));
    },

    zoomOut: async (tabId) => {
      const current = tabStates.get(tabId)?.zoomFactor ?? DEFAULT_PREVIEW_ZOOM_FACTOR;
      await setZoom(tabId, stepPreviewZoomFactor(current, -1));
    },

    resetZoom: async (tabId) => {
      await setZoom(tabId, DEFAULT_PREVIEW_ZOOM_FACTOR);
    },

    setZoomFactor: setZoom,

    hardReload: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_hard_reload", { tabId });
    },

    setColorScheme: async (tabId, colorScheme) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_set_color_scheme", { tabId, colorScheme });
      const existing = tabStates.get(tabId);
      if (existing) {
        tabStates.set(tabId, { ...existing, colorScheme });
      }
    },

    setAudioMuted: noopAsync,
    findInPage: noopAsync,
    stopFindInPage: noopAsync,
    setShown: noopAsync,
    setCaptureDrawn: noopAsync,

    openDevTools: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_open_devtools", { tabId });
    },

    clearCookies: (environmentId, profileId) =>
      clearBrowsingData(environmentId, profileId, "cookies"),
    clearCache: (environmentId, profileId) => clearBrowsingData(environmentId, profileId, "cache"),

    getPreviewConfig: async (_environmentId, profileId) => ({
      partition: profileId ?? "default",
      webPreferences: "",
      preloadUrl: null,
    }),

    // Out-of-scope Electron-only preview features kept as safe no-ops.
    onTunnelAccessRequest: noopUnsubscribe,
    resolveTunnelAccess: noopAsync,
    forwardPort: async (environmentId, remotePort) => ({
      environmentId,
      remotePort,
      localPort: remotePort,
    }),
    stopPortForward: noopAsync,
    listPortForwards: async () => [],
    sharesLoopback: async () => true,
    onPortForwards: noopUnsubscribe,
    listBrowserImportSources: async () => [],
    importBrowserCookies: async () => ({
      importedCount: 0,
      skippedCount: 0,
      failures: [],
    }),
    setAnnotationTheme: noopAsync,
    setAnnotationSendEnabled: async (tabId, enabled) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_set_annotation_send_enabled", { tabId, enabled });
    },
    annotationVoice: {
      onEvent: noopUnsubscribe,
      update: noopAsync,
    },
    pickElement: async (tabId) => {
      if (!checkTauri()) return null;
      const picked = await invokeFn<TauriPreviewPickedElementPayload | null>(
        "preview_pick_element",
        { tabId },
      );
      if (!picked) return null;
      return mapTauriPickedElementToSubmissionResult(picked);
    },
    cancelPickElement: async (tabId) => {
      if (!checkTauri()) return;
      await invokeFn<void>("preview_cancel_pick_element", { tabId });
    },
    captureScreenshot: async () => ({
      ok: false,
      code: "capture-unavailable",
      message: "Preview screenshots are not supported in the Tauri preview host.",
    }),
    revealArtifact: noopAsync,
    copyArtifactToClipboard: noopAsync,
    pictureInPicture: {
      open: noopAsync,
      close: noopAsync,
    },
    recording: {
      onInput: noopUnsubscribe,
      startScreencast: async () => ({
        ok: false,
        code: "capture-unavailable",
        message: "Preview recording is not supported in the Tauri preview host.",
      }),
      stopScreencast: noopAsync,
      save: async () => {
        throw new Error("Preview recording is not supported in the Tauri preview host.");
      },
    },

    onStateChange: (listener) => {
      stateListeners.add(listener);
      ensureStateEventSubscription();
      // Replay any cached tab state asynchronously so late subscribers never miss initial creation.
      if (tabStates.size > 0) {
        const snapshot = [...tabStates.entries()];
        queueMicrotask(() => {
          if (!stateListeners.has(listener)) return;
          for (const [tabId, state] of snapshot) {
            listener(tabId, state);
          }
        });
      }
      return () => {
        stateListeners.delete(listener);
      };
    },

    onPointerEvent: noopUnsubscribe,

    onOpenLink: (listener) => {
      openLinkListeners.add(listener);
      ensureNewWindowEventSubscription();
      return () => {
        openLinkListeners.delete(listener);
      };
    },

    onFindResult: noopUnsubscribe,
  };
}
