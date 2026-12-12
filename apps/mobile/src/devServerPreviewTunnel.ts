// Opens the optional native loopback relay so a preview keeps root paths, assets and hot reload.
import type { PreviewProxy, PreviewTunnel } from "./devServerPreview.ts";

/** The native module contract. It returns only a loopback port to JavaScript. */
export interface NativePreviewRelay {
  open(httpBaseUrl: string, bearerToken: string, tunnelPath: string): Promise<number>;
  close(localPort: number): Promise<void>;
}

export interface NativePreviewRelayInput {
  /** The validated pairing origin. */
  readonly httpBaseUrl: string;
  readonly bearerToken: string;
  /** The daemon-issued path for the one authorized preview port. */
  readonly tunnelPath: string;
  /** Aborts when the daemon session ends. The relay closes with it. */
  readonly signal: AbortSignal;
}

/** Accepts only a daemon tunnel path for a single preview capability. */
export function isPreviewTunnelPath(path: string): boolean {
  return /^\/api\/preview-tunnel\/[A-Za-z0-9_-]+$/.test(path);
}

/** Describes the native relay's IPv4 loopback listener as a preview served from its root. */
export function createLoopbackPreviewProxy(localPort: number): PreviewProxy | null {
  if (!Number.isInteger(localPort) || localPort < 1 || localPort > 65_535) return null;
  const origin = `http://127.0.0.1:${localPort}`;
  return { url: origin + "/", origin, pathPrefix: "/" };
}

/**
 * Starts a native relay for one preview tunnel. Resolves null when the relay is missing, the
 * path is invalid, opening fails, or the session ended, so the caller keeps the path proxy.
 * Closing is idempotent and also happens when `signal` aborts.
 */
export async function openNativePreviewRelay(
  relay: NativePreviewRelay | null,
  input: NativePreviewRelayInput,
): Promise<PreviewTunnel | null> {
  const { signal } = input;
  if (!relay || signal.aborted || !isPreviewTunnelPath(input.tunnelPath)) return null;
  const nativeRelay = relay;
  let localPort: number;
  try {
    localPort = await nativeRelay.open(input.httpBaseUrl, input.bearerToken, input.tunnelPath);
  } catch {
    return null;
  }
  let closing: Promise<void> | undefined;
  function close() {
    signal.removeEventListener("abort", close);
    closing ??= nativeRelay.close(localPort).catch(() => {});
    return closing;
  }
  const proxy = createLoopbackPreviewProxy(localPort);
  if (!proxy || signal.aborted) {
    await close();
    return null;
  }
  signal.addEventListener("abort", close, { once: true });
  return { proxy, close };
}
