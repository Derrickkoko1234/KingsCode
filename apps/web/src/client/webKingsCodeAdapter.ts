import type { KingsCodeDaemonClient } from "@kingscode/client/daemonClient";
import type { KingsCodePlatformHooks } from "@kingscode/client/kingsCodePlatformHooks";
import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, listAvailableEditorsNative } from "../bridge/tauriNative";
import { notifyBrowserSessionLost } from "../environments/primary/auth";
import { randomUUID } from "../lib/utils";
import { createKingsCodeRpcSessionLayer } from "@kingscode/client/kingsCodeAdapter";
import { createWebDaemonClient, getKingsCodeDaemonClient } from "./webDaemonClient";
import { createWebPreviewRegistry } from "./webKingsCodePreview";

const webKingsCodePlatform: KingsCodePlatformHooks = {
  getDaemonClient: (getBootstrap) =>
    getBootstrap === undefined ? getKingsCodeDaemonClient() : createWebDaemonClient(getBootstrap),

  subscribeLifecycle(event, listener) {
    if (typeof window === "undefined") return () => {};
    const target = window;
    const name = event === "foreground" ? "focus" : "online";
    target.addEventListener(name, listener);
    return () => target.removeEventListener(name, listener);
  },

  onBrowserSessionLost: () => {
    notifyBrowserSessionLost();
  },
  listLocalEditors: listAvailableEditorsNative,
  async openLocalEditor({ cwd, editor }) {
    if (isTauriRuntime()) {
      await invoke<void>("open_in_editor", { editorId: editor, path: cwd });
    }
  },

  createSubscriptionId: randomUUID,
  createLocalPreview: (input) => ({
    registry: createWebPreviewRegistry(input),
    canFallbackToDesktop: isTauriRuntime,
  }),
};

export function createWebKingsCodeRpcSessionLayer(clientOverride?: KingsCodeDaemonClient) {
  return createKingsCodeRpcSessionLayer(webKingsCodePlatform, clientOverride);
}
