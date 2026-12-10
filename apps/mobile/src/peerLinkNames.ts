// Looks up display names through the machine that holds the peer links.
import type { PeerLinkName } from "@t3tools/contracts";
import { useEffect, useState } from "react";

import type { PeerLinkSession } from "./watchPeerThread.ts";

/** Keeps the last names while the same machine reconnects. A missing name can use the lineage label. */
export function usePeerLinkNames(session: PeerLinkSession | undefined, enabled: boolean) {
  const [links, setLinks] = useState<readonly PeerLinkName[]>([]);
  useEffect(() => {
    if (!session?.supported || !enabled) return;
    const controller = new AbortController();
    void session.names(controller.signal).then(
      ({ links }) => {
        if (!controller.signal.aborted) setLinks(links);
      },
      () => {},
    );
    return () => controller.abort();
  }, [session, enabled]);
  return links;
}
