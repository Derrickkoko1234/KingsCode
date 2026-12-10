// Keeps pull request results during reconnects and scopes reads to the focused route.
import { useEffect, useState } from "react";

import { pullRequestReadError, type PullRequestSession } from "./pullRequests.ts";

type Read<Value> = (signal: AbortSignal) => Promise<Value>;

/** Refreshes a mounted PR surface when the machine publishes web's PR refresh event. */
export function usePullRequestRefreshes(session: PullRequestSession | undefined) {
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    return session?.subscribeRefreshes(
      () => setRevision((value) => value + 1),
      () => {},
    );
  }, [session]);
  return revision;
}

/** Runs a scoped read and keeps its last good answer while refreshing or disconnected. */
export function usePullRequestRead<Value>(
  read: Read<Value> | undefined,
  revision: number,
  fallback: string,
) {
  const [snapshot, setSnapshot] = useState<{
    readonly read: Read<Value>;
    readonly revision: number;
    readonly value?: Value;
    readonly error?: string;
  }>();
  useEffect(() => {
    if (!read) return;
    const request = new AbortController();
    void read(request.signal).then(
      (value) => {
        if (!request.signal.aborted) setSnapshot({ read, revision, value });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        setSnapshot((previous) => ({
          read,
          revision,
          value: previous?.value,
          error: pullRequestReadError(error, fallback),
        }));
      },
    );
    return () => request.abort();
  }, [read, revision, fallback]);

  const isCurrent = read !== undefined && snapshot?.read === read && snapshot.revision === revision;
  return {
    value: snapshot?.value,
    error: isCurrent ? snapshot.error : undefined,
    loading: read !== undefined && !isCurrent,
  };
}
