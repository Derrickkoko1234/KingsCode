import type { ServerConfig } from "@t3tools/contracts";
import { useEffect, useState } from "react";

import type { ThreadSession } from "./watchThread.ts";

/** Observes a session's composer settings and provider catalog without reusing a different host's config. */
export function useComposerConfig(session: ThreadSession | undefined): ServerConfig | undefined {
  const [snapshot, setSnapshot] = useState<{
    readonly session: ThreadSession;
    readonly config: ServerConfig;
  }>();
  useEffect(() => {
    if (!session) return;
    return session.subscribeComposerConfig((config) => setSnapshot({ session, config }));
  }, [session]);
  return snapshot?.session === session ? snapshot?.config : undefined;
}
