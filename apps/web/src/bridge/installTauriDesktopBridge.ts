import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import type { DaemonBootstrap } from "@kingscode/protocol";
import {
  PRIMARY_LOCAL_ENVIRONMENT_ID,
  type DesktopBridge,
  type DesktopPreviewBridge,
  type DesktopUpdateActionResult,
  type DesktopUpdateCheckResult,
  type DesktopUpdateState,
} from "@t3tools/contracts";

import {
  loadTestBootstrapIfConfigured,
  setKingsCodeDaemonBootstrap,
} from "../client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "../client/daemonClient";
import { readBrowserClientSettings, writeBrowserClientSettings } from "../clientPersistenceStorage";
import { showContextMenuFallback } from "../contextMenuFallback";

const KINGSCODE_LOCAL_ENVIRONMENT_ID = "kingscode-local";

const CONNECTION_CATALOG_STORAGE_KEY = "kingscode:connection-catalog:v1";

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function detectElectronStylePlatform(): "darwin" | "win32" | "linux" {
  const hint =
    typeof navigator !== "undefined"
      ? `${navigator.platform} ${navigator.userAgent}`.toLowerCase()
      : "";
  if (hint.includes("mac")) return "darwin";
  if (hint.includes("win")) return "win32";
  return "linux";
}

function noopUnsubscribe(): () => void {
  return () => undefined;
}

async function noopAsync(): Promise<void> {}

function createDisabledUpdateState(): DesktopUpdateState {
  return {
    enabled: false,
    status: "disabled",
    channel: "latest",
    currentVersion: "0.1.0",
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    availableVersion: null,
    downloadedVersion: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: null,
    message: null,
    errorContext: null,
    canRetry: false,
  };
}

function createDisabledPreviewBridge(): DesktopPreviewBridge {
  return {
    setForwardedShortcuts: noopAsync,
    createTab: noopAsync,
    closeTab: noopAsync,
    registerWebview: noopAsync,
    navigate: noopAsync,
    goBack: noopAsync,
    goForward: noopAsync,
    refresh: noopAsync,
    stopLoading: noopAsync,
    zoomIn: noopAsync,
    zoomOut: noopAsync,
    resetZoom: noopAsync,
    setZoomFactor: noopAsync,
    hardReload: noopAsync,
    setColorScheme: noopAsync,
    setAudioMuted: noopAsync,
    findInPage: noopAsync,
    stopFindInPage: noopAsync,
    setShown: noopAsync,
    setCaptureDrawn: noopAsync,
    openDevTools: noopAsync,
    clearCookies: noopAsync,
    clearCache: noopAsync,
    getPreviewConfig: async () => ({
      partition: "default",
      webPreferences: "",
      preloadUrl: null,
    }),
    onTunnelAccessRequest: noopUnsubscribe,
    resolveTunnelAccess: noopAsync,
    forwardPort: async (_environmentId, remotePort) => ({
      environmentId: _environmentId,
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
    setAnnotationSendEnabled: noopAsync,
    annotationVoice: {
      onEvent: noopUnsubscribe,
      update: noopAsync,
    },
    pickElement: async () => null,
    cancelPickElement: noopAsync,
    captureScreenshot: async () => ({
      ok: false,
      code: "capture-unavailable",
      message: "Embedded browser preview is deferred to post-v1.",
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
        message: "Embedded browser preview recording is deferred to post-v1.",
      }),
      stopScreencast: noopAsync,
      save: async () => {
        throw new Error("Embedded browser preview is deferred to post-v1.");
      },
    },
    onStateChange: noopUnsubscribe,
    onPointerEvent: noopUnsubscribe,
    onOpenLink: noopUnsubscribe,
    onFindResult: noopUnsubscribe,
  };
}

function isInteractiveOrNoDragElement(target: EventTarget | null, dragRegion: Element): boolean {
  if (!(target instanceof Element)) {
    return true;
  }

  if (
    target.closest(
      'button, a, input, textarea, select, option, label, summary, [contenteditable], [role="button"], [role="menuitem"], [role="tab"], [role="switch"], [role="checkbox"], [role="slider"], .no-drag',
    )
  ) {
    return true;
  }

  let current: Element | null = target;
  while (current && current !== dragRegion) {
    const appRegion = window
      .getComputedStyle(current)
      .getPropertyValue("-webkit-app-region")
      .trim();
    if (appRegion === "no-drag") {
      return true;
    }
    current = current.parentElement;
  }

  return false;
}

export function isWindowCloseShortcut(
  event: Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "key">,
): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    !event.altKey &&
    !event.shiftKey &&
    event.key.toLowerCase() === "w"
  );
}

/**
 * Keeps Cmd/Ctrl+W from closing the Tauri desktop window when no inner panel shortcut consumes it.
 */
export function installWindowCloseShortcutGuard(
  target: Pick<Window, "addEventListener" | "removeEventListener"> = window,
): () => void {
  const onKeyDown = (event: KeyboardEvent) => {
    if (isWindowCloseShortcut(event)) {
      event.preventDefault();
    }
  };
  target.addEventListener("keydown", onKeyDown);
  return () => {
    target.removeEventListener("keydown", onKeyDown);
  };
}

/**
 * Mirrors the window's fullscreen state for the bridge's synchronous getter. macOS hides the
 * traffic lights in fullscreen, so the sidebar drops their reserved inset only when this flips.
 */
function createWindowFullscreenTracker() {
  let isFullscreen = false;
  const listeners = new Set<(fullscreen: boolean) => void>();
  const refresh = async () => {
    try {
      const next = await getCurrentWindow().isFullscreen();
      if (next === isFullscreen) return;
      isFullscreen = next;
      for (const listener of listeners) listener(next);
    } catch {
      // Keep the last known state; the inset is cosmetic.
    }
  };
  void refresh();
  // Entering or leaving fullscreen always resizes the window; Tauri has no dedicated event.
  void getCurrentWindow()
    .onResized(() => void refresh())
    .catch(() => undefined);
  return {
    get: () => isFullscreen,
    subscribe: (listener: (fullscreen: boolean) => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

function installTitlebarDragSupport(platform: "darwin" | "win32" | "linux"): void {
  if (platform === "darwin") {
    // Match upstream Electron preload reservation for macOS traffic lights.
    document.documentElement.style.setProperty("--desktop-window-controls-inset", "90px");
  }

  window.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || !(event.target instanceof Element)) {
      return;
    }

    const dragRegion = event.target.closest(".drag-region, [data-tauri-drag-region]");
    if (!dragRegion || isInteractiveOrNoDragElement(event.target, dragRegion)) {
      return;
    }

    const appWindow = getCurrentWindow();
    if (event.detail === 2) {
      void appWindow.toggleMaximize();
      return;
    }
    void appWindow.startDragging();
  });
}

/**
 * Sends a desktop OS notification when running inside Tauri and the window is
 * currently unfocused.
 */
export async function notifyIfUnfocused(title: string, body: string): Promise<void> {
  if (!isTauriRuntime() || typeof document === "undefined" || document.hasFocus()) {
    return;
  }
  try {
    let granted = await isPermissionGranted();
    if (!granted) {
      const permission = await requestPermission();
      granted = permission === "granted";
    }
    if (granted) {
      sendNotification({ title, body });
    }
  } catch {
    // Notification delivery is best-effort and must not disrupt the event stream.
  }
}

/**
 * Installs a Tauri v2 `window.desktopBridge` shim before `main.tsx` loads so the
 * forked T3 Code UI activates desktop layout, dialogs, external links, and theming,
 * and retrieves the in-memory `DaemonBootstrap` over Tauri IPC.
 */
export async function installTauriDesktopBridge(): Promise<void> {
  if (!isTauriRuntime()) {
    const testBootstrap = await loadTestBootstrapIfConfigured();
    if (testBootstrap) {
      // Pre-warm the daemon WebSocket while main.tsx evaluates.
      void getKingsCodeDaemonClient()
        .ensureConnected()
        .catch(() => undefined);
    }
    return;
  }
  if (window.desktopBridge !== undefined) {
    return;
  }

  let bootstrap: DaemonBootstrap | null = null;
  try {
    bootstrap = await invoke<DaemonBootstrap>("get_daemon_bootstrap");
    setKingsCodeDaemonBootstrap(bootstrap);
    // Pre-warm the daemon WebSocket in parallel while main.tsx imports and renders.
    void getKingsCodeDaemonClient()
      .ensureConnected()
      .catch(() => undefined);
  } catch (error) {
    console.warn("[KingsCode] Failed to fetch embedded daemon bootstrap:", error);
    setKingsCodeDaemonBootstrap(null);
  }

  const platform = detectElectronStylePlatform();
  installTitlebarDragSupport(platform);
  installWindowCloseShortcutGuard();
  const fullscreenTracker = createWindowFullscreenTracker();

  const stageLabel = import.meta.env.DEV ? "Dev" : "Beta";

  const bridge: DesktopBridge = {
    getAppBranding: () => ({
      baseName: "KingsCode",
      stageLabel,
      displayName: "KingsCode",
    }),
    getDatabaseMigrationProgress: async () => null,
    getRelayTelemetryEnabled: () => false,
    getPathForFile: (file) => file.name,
    getClientPlatform: () => platform,
    restartAudioService: async () => false,
    setNotificationBadge: noopAsync,
    onNotificationBadgeClear: noopUnsubscribe,
    onTrackpadScrollBegin: noopUnsubscribe,
    onTrackpadScrollEnd: noopUnsubscribe,
    revealWindow: async () => {
      const appWindow = getCurrentWindow();
      await appWindow.show();
      await appWindow.setFocus();
    },
    getSystemLocale: () => (typeof navigator !== "undefined" ? navigator.language || null : null),
    getPreferredSystemLanguages: () =>
      typeof navigator !== "undefined" ? [...navigator.languages] : [],
    getPrimaryPasteEnabled: () => true,
    getLocalEnvironmentBootstraps: () =>
      bootstrap
        ? [
            {
              id: PRIMARY_LOCAL_ENVIRONMENT_ID,
              label: "KingsCode Local",
              httpBaseUrl: bootstrap.httpUrl,
              wsBaseUrl: bootstrap.wsUrl,
            },
          ]
        : [],
    getLocalEnvironmentEnabled: () => bootstrap !== null,
    setLocalEnvironmentEnabled: noopAsync,
    getHostEnvironmentId: async () => (bootstrap ? KINGSCODE_LOCAL_ENVIRONMENT_ID : null),
    // Keep empty so T3's `makePrimaryBroker` skips HTTP `/api/auth/ws-token` exchange;
    // the Rust daemon authenticates via first-frame WebSocket `auth` in `KingsCodeDaemonClient`.
    getLocalEnvironmentBearerToken: async () => "",
    getClientSettings: async () => readBrowserClientSettings(),
    setClientSettings: async (settings) => {
      writeBrowserClientSettings(settings);
    },
    getConnectionCatalog: async () => {
      try {
        return window.localStorage.getItem(CONNECTION_CATALOG_STORAGE_KEY);
      } catch {
        return null;
      }
    },
    setConnectionCatalog: async (catalog) => {
      try {
        window.localStorage.setItem(CONNECTION_CATALOG_STORAGE_KEY, catalog);
        return true;
      } catch {
        return false;
      }
    },
    discoverSshHosts: async () => [],
    resolveSshHost: async () => {
      throw new Error("SSH environments are out of scope in v1.");
    },
    requestSnapShotPermissions: noopAsync,
    getSnapShotState: async () => ({
      mode: "unavailable",
      shortcut: { kind: "both-shift-keys" },
      shortcutRegistered: false,
      shortcutMessage: null,
      message: null,
    }),
    setupSnapShot: noopAsync,
    previewSnapShotConfig: async () => null,
    applySnapShotConfig: async () => ({ backupPath: null, warning: null }),
    checkSnapShotShortcut: async () => ({ available: false, message: null }),
    setSnapShotShortcutSuppressed: noopAsync,
    listPendingSnapShots: async () => [],
    readSnapShot: async () => {
      throw new Error("SnapShot capture is out of scope in v1.");
    },
    setSnapShotAnimationDestination: noopAsync,
    dismissSnapShotAnimation: noopAsync,
    acknowledgeSnapShot: noopAsync,
    ensureSshEnvironment: async () => {
      throw new Error("SSH environments are out of scope in v1.");
    },
    disconnectSshEnvironment: noopAsync,
    fetchSshEnvironmentDescriptor: async () => {
      throw new Error("SSH environments are out of scope in v1.");
    },
    bootstrapSshBearerSession: async () => {
      throw new Error("SSH environments are out of scope in v1.");
    },
    fetchSshSessionState: async () => {
      throw new Error("SSH environments are out of scope in v1.");
    },
    onSshPasswordPrompt: noopUnsubscribe,
    onSshPasswordPromptSettled: noopUnsubscribe,
    resolveSshPasswordPrompt: noopAsync,
    getServerExposureState: async () => ({
      mode: "local-only",
      endpointUrl: null,
      advertisedHost: null,
      tailscaleServeEnabled: false,
      tailscaleServePort: 0,
    }),
    setServerExposureMode: async () => ({
      mode: "local-only",
      endpointUrl: null,
      advertisedHost: null,
      tailscaleServeEnabled: false,
      tailscaleServePort: 0,
    }),
    setTailscaleServeEnabled: async () => ({
      mode: "local-only",
      endpointUrl: null,
      advertisedHost: null,
      tailscaleServeEnabled: false,
      tailscaleServePort: 0,
    }),
    getAdvertisedEndpoints: async () => [],
    getWslState: async () => ({
      enabled: false,
      distro: null,
      available: false,
      wslOnly: false,
      distros: [],
      preflightError: null,
    }),
    setWslBackendEnabled: async () => ({
      enabled: false,
      distro: null,
      available: false,
      wslOnly: false,
      distros: [],
      preflightError: null,
    }),
    setWslDistro: async () => ({
      enabled: false,
      distro: null,
      available: false,
      wslOnly: false,
      distros: [],
      preflightError: null,
    }),
    setWslOnly: async () => ({
      enabled: false,
      distro: null,
      available: false,
      wslOnly: false,
      distros: [],
      preflightError: null,
    }),
    pickFolder: async (options) => {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Open Project Folder",
        ...(options?.initialPath ? { defaultPath: options.initialPath } : {}),
      });
      return typeof selected === "string" ? selected : null;
    },
    toLocalBackendPath: async (_backendId, windowsPath) => windowsPath,
    pickProjectFavicon: async () => null,
    pickThemeFiles: async () => null,
    setTheme: async (theme) => {
      await getCurrentWindow().setTheme(theme === "system" ? null : theme);
    },
    showContextMenu: (items, position, source) => showContextMenuFallback(items, position, source),
    receiveProviderAuthCallback: async () => {
      throw new Error("Provider OAuth loopback callback is not configured.");
    },
    cancelProviderAuthCallback: noopAsync,
    startFileDrag: async () => false,
    openExternal: async (url) => {
      try {
        await invoke<void>("open_external_url", { url });
        return true;
      } catch {
        return false;
      }
    },
    readMedia: async () => null,
    openSystemSettings: async () => false,
    checkSystemPermission: async () => false,
    probeRemoteEditors: async () => [],
    pasteAsText: noopAsync,
    onMenuAction: noopUnsubscribe,
    onSnapShotEvent: noopUnsubscribe,
    onQuitShortcut: noopUnsubscribe,
    getWindowFullscreenState: fullscreenTracker.get,
    onWindowFullscreenStateChange: fullscreenTracker.subscribe,
    getWindowZoomFactor: () => 1,
    getUpdateState: async () => {
      if (!isTauriRuntime()) {
        return createDisabledUpdateState();
      }
      try {
        return await invoke<DesktopUpdateState>("get_desktop_update_state");
      } catch {
        return createDisabledUpdateState();
      }
    },
    setUpdateChannel: async () => {
      if (!isTauriRuntime()) {
        return createDisabledUpdateState();
      }
      try {
        return await invoke<DesktopUpdateState>("get_desktop_update_state");
      } catch {
        return createDisabledUpdateState();
      }
    },
    checkForUpdate: async (): Promise<DesktopUpdateCheckResult> => {
      if (!isTauriRuntime()) {
        return { checked: false, state: createDisabledUpdateState() };
      }
      try {
        return await invoke<DesktopUpdateCheckResult>("check_desktop_update");
      } catch {
        return { checked: false, state: createDisabledUpdateState() };
      }
    },
    downloadUpdate: async (): Promise<DesktopUpdateActionResult> => {
      if (!isTauriRuntime()) {
        return {
          accepted: false,
          completed: false,
          state: createDisabledUpdateState(),
        };
      }
      try {
        return await invoke<DesktopUpdateActionResult>("download_and_install_desktop_update");
      } catch {
        return {
          accepted: false,
          completed: false,
          state: createDisabledUpdateState(),
        };
      }
    },
    installUpdate: async (expectedVersion?: string): Promise<DesktopUpdateActionResult> => {
      if (!isTauriRuntime()) {
        return {
          accepted: false,
          completed: false,
          state: createDisabledUpdateState(),
        };
      }
      try {
        return await invoke<DesktopUpdateActionResult>("download_and_install_desktop_update", {
          expectedVersion: expectedVersion ?? null,
          restart: true,
        });
      } catch {
        return {
          accepted: false,
          completed: false,
          state: createDisabledUpdateState(),
        };
      }
    },
    onUpdateState: (listener) => {
      if (!isTauriRuntime()) {
        return () => undefined;
      }
      let disposed = false;
      let unlisten: (() => void) | null = null;
      void listen<DesktopUpdateState>("kingscode://update-state", (event) => {
        if (!disposed) {
          listener(event.payload);
        }
      })
        .then((fn) => {
          if (disposed) {
            fn();
          } else {
            unlisten = fn;
          }
        })
        .catch(() => undefined);
      return () => {
        disposed = true;
        if (unlisten !== null) {
          unlisten();
          unlisten = null;
        }
      };
    },
    cliCommand: {
      getState: async () => ({
        supported: false,
        installedPath: null,
        onPath: false,
        launcherPath: null,
      }),
      install: async () => ({
        supported: false,
        installedPath: null,
        onPath: false,
        launcherPath: null,
      }),
      uninstall: async () => ({
        supported: false,
        installedPath: null,
        onPath: false,
        launcherPath: null,
      }),
      addToPath: async () => ({
        supported: false,
        installedPath: null,
        onPath: false,
        launcherPath: null,
      }),
    },
    webLinks: {
      setReady: noopAsync,
      onOpen: noopUnsubscribe,
    },
    appActivation: {
      setReady: noopAsync,
      complete: noopAsync,
      onRequest: noopUnsubscribe,
    },
    preview: createDisabledPreviewBridge(),
  };

  window.desktopBridge = bridge;
}
