import { getKingsCodeDaemonBootstrap } from "@kingscode/client/daemonBootstrap";

let desktopBearerTokenPromise: Promise<string> | null = null;

export function readDesktopPrimaryBearerToken(): Promise<string | null> {
  // The embedded KingsCode daemon holds its per-launch owner token in memory and rejects
  // credentialed cookie requests, so primary HTTP calls always authorize with this Bearer token.
  const kingsCodeToken = getKingsCodeDaemonBootstrap()?.token?.trim();
  if (kingsCodeToken) {
    return Promise.resolve(kingsCodeToken);
  }
  if (typeof window === "undefined") {
    return Promise.resolve(null);
  }
  const bridge = window.desktopBridge;
  if (!bridge) {
    return Promise.resolve(null);
  }

  desktopBearerTokenPromise ??= bridge.getLocalEnvironmentBearerToken().catch((error) => {
    desktopBearerTokenPromise = null;
    throw error;
  });
  return desktopBearerTokenPromise;
}

export function __resetDesktopPrimaryAuthForTests(): void {
  desktopBearerTokenPromise = null;
}
