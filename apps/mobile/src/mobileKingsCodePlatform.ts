import { KingsCodeDaemonClient } from "@kingscode/client/daemonClient";
import type { KingsCodePlatformHooks } from "@kingscode/client/kingsCodePlatformHooks";
import { randomUUID } from "expo-crypto";
import { addNetworkStateListener, getNetworkStateAsync } from "expo-network";
import { AppState } from "react-native";

/** Reports transitions into and out of the foreground. */
export function subscribeAppActive(listener: (isActive: boolean) => void): () => void {
  let isActive = AppState.currentState === "active";
  const subscription = AppState.addEventListener("change", (state) => {
    const nextActive = state === "active";
    if (nextActive === isActive) return;
    isActive = nextActive;
    listener(isActive);
  });
  return () => subscription.remove();
}

/** Reports network changes, including switches between available routes. */
export function subscribeNetwork(listener: (isConnected: boolean) => void): () => void {
  const subscription = addNetworkStateListener((state) => {
    if (state.isConnected !== undefined) listener(state.isConnected);
  });
  return () => subscription.remove();
}

/** Provides the session adapter with native lifecycle events and remote bearer transport. */
export const mobileKingsCodePlatform: KingsCodePlatformHooks = {
  skipHostMaintenance: true,
  getDaemonClient(getBootstrap) {
    if (!getBootstrap) throw new Error("Mobile sessions require a remote bearer connection.");
    // The mobile watcher owns reconnects and commands must finish on their current socket.
    return new KingsCodeDaemonClient(getBootstrap, { reconnectOnRequest: false });
  },
  subscribeLifecycle(event, listener) {
    if (event === "foreground") {
      return subscribeAppActive((isActive) => {
        if (isActive) listener();
      });
    }
    let wasConnected: boolean | undefined;
    const unsubscribe = subscribeNetwork((isConnected) => {
      const isRestored = isConnected && wasConnected === false;
      wasConnected = isConnected;
      if (isRestored) listener();
    });
    void getNetworkStateAsync()
      .then((state) => {
        wasConnected ??= state.isConnected;
      })
      .catch(() => {});
    return unsubscribe;
  },
  createSubscriptionId: randomUUID,
};
