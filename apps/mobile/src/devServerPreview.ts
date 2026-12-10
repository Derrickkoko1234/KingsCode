// Validates preview targets and keeps tunnel capabilities within the current preview.

export interface PreviewProxy {
  readonly url: string;
  readonly origin: string;
  readonly pathPrefix: string;
}

export interface PreviewTunnel {
  readonly proxy: PreviewProxy;
  readonly close: () => Promise<void>;
}

/** Accepts a decimal TCP port, including input copied with surrounding whitespace. */
export function parsePreviewPort(input: string): number | null {
  const value = input.trim();
  if (!/^\d+$/.test(value)) return null;
  const port = Number(value);
  return port >= 1 && port <= 65_535 ? port : null;
}

/** Uses exact loopback addresses recognized by the daemon to disambiguate dual-stack listeners. */
export function previewLoopbackHost(host: unknown): string | undefined {
  return host === "127.0.0.1" || host === "[::1]" ? host : undefined;
}

/** Builds a proxy URL on the already validated pairing origin. */
export function createPreviewProxy(httpBaseUrl: string, proxyPath: string): PreviewProxy | null {
  if (!/^\/api\/preview-proxy\/[A-Za-z0-9_-]+\/$/.test(proxyPath)) return null;
  const base = new URL(httpBaseUrl);
  if (base.protocol !== "https:" && base.protocol !== "http:") return null;
  return { url: base.origin + proxyPath, origin: base.origin, pathPrefix: proxyPath };
}

function proxyPathname(proxy: PreviewProxy, candidate: string): string | null {
  if (!candidate.startsWith(proxy.url)) return null;
  try {
    const url = new URL(candidate);
    return url.origin === proxy.origin && url.pathname.startsWith(proxy.pathPrefix)
      ? url.pathname
      : null;
  } catch {
    return null;
  }
}

/** Allows only navigation inside this capability's slash-delimited path on the paired origin. */
export function isPreviewNavigationAllowed(proxy: PreviewProxy, candidate: string): boolean {
  return proxyPathname(proxy, candidate) !== null;
}

/** Returns only the dev server pathname, with any echoed capability hidden. */
export function getDisplayedPreviewPath(proxy: PreviewProxy, candidate: string): string | null {
  const pathname = proxyPathname(proxy, candidate);
  if (pathname === null) return null;
  const path = "/" + pathname.slice(proxy.pathPrefix.length);
  const proxyToken = proxy.pathPrefix.split("/").at(-2);
  // Decode one byte at a time so malformed escaping cannot hide a reflected token.
  const decodedPath = path.replace(/%([\da-f]{2})/gi, (_, byte: string) =>
    String.fromCharCode(Number.parseInt(byte, 16)),
  );
  return proxyToken && decodedPath.includes(proxyToken) ? "/" : path;
}

/** Closes the tunnel on disposal, including opens that complete after disposal. */
export function watchPreviewTunnel(
  open: () => Promise<PreviewTunnel>,
  onReady: (proxy: PreviewProxy) => void,
  onError: () => void,
): () => void {
  let disposed = false;
  let tunnel: PreviewTunnel | undefined;
  function close(opened: PreviewTunnel) {
    void opened.close().catch(() => {});
  }
  void open().then(
    (opened) => {
      if (disposed) close(opened);
      else {
        tunnel = opened;
        onReady(opened.proxy);
      }
    },
    () => {
      if (!disposed) onError();
    },
  );
  return () => {
    if (disposed) return;
    disposed = true;
    if (tunnel) close(tunnel);
    tunnel = undefined;
  };
}
