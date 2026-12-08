/**
 * In-memory per-thread preview session registry backing the `preview.*` and
 * `subscribePreviewEvents` RPC methods in KingsCode's adapter.
 *
 * Each thread owns an independent set of desktop preview tabs with monotonic
 * revision numbers and a stable `serverEpoch` matching `previewStateStore.ts`.
 */
import {
  FILL_PREVIEW_VIEWPORT,
  PreviewClearProfileError,
  PreviewInvalidUrlError,
  PreviewSessionLookupError,
  PreviewTabId,
  type PreviewAdjustInput,
  type PreviewClearProfileInput,
  type PreviewCloseInput,
  type PreviewEvent,
  type PreviewListInput,
  type PreviewListResult,
  type PreviewOpenInput,
  type PreviewReportProfilesInput,
  type PreviewReportStatusInput,
  type PreviewResizeInput,
  type PreviewSessionSnapshot,
} from "@t3tools/contracts";
import { isPreviewUrlNormalizationError, normalizePreviewUrl } from "@t3tools/shared/preview";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";

import { clearTauriPreviewProfileData } from "~/bridge/tauriPreviewBridge";
import { randomUUID } from "~/lib/utils";
import { trackTelemetryEvent } from "./telemetryClient";

interface PreviewForward {
  readonly baseUrl: string;
  readonly close: Effect.Effect<void>;
}

interface ActivePreviewForward extends PreviewForward {
  readonly key: string;
  tabs: number;
}

export interface PreviewLoopbackTarget {
  readonly port: number;
  readonly host?: "127.0.0.1" | "[::1]";
}

// The web client carries this metadata through snapshot updates without serializing it.
const forwardedUrl = Symbol("forwardedPreviewUrl");

type KingsCodePreviewSnapshot = PreviewSessionSnapshot & {
  readonly [forwardedUrl]?: { readonly originalBaseUrl: string; readonly forwardedBaseUrl: string };
};

/** Returns the remote address for an in-app URL loaded through this tab's forward. */
export function originalPreviewUrl(snapshot: KingsCodePreviewSnapshot | null, url: string): string {
  const forward = snapshot?.[forwardedUrl];
  return forward && url.startsWith(forward.forwardedBaseUrl)
    ? `${forward.originalBaseUrl}${url.slice(forward.forwardedBaseUrl.length)}`
    : url;
}

/** Uses the tab's existing forward for navigation to another path on the same remote origin. */
export function existingForwardedPreviewUrl(
  snapshot: KingsCodePreviewSnapshot | null,
  url: string,
): string | undefined {
  const forward = snapshot?.[forwardedUrl];
  if (forward && url.startsWith(forward.originalBaseUrl)) {
    return `${forward.forwardedBaseUrl}${url.slice(forward.originalBaseUrl.length)}`;
  }
  return undefined;
}

export interface KingsCodePreviewRegistryOptions {
  readonly clearProfileData?: (profileId: string) => Promise<void>;
  readonly now?: () => string;
  readonly createTabId?: () => string;
  readonly serverEpoch?: string;
  readonly openForward?: (target: PreviewLoopbackTarget) => Effect.Effect<PreviewForward, Error>;
  readonly defaultForwardHost?: PreviewLoopbackTarget["host"];
}

export interface KingsCodePreviewRegistry {
  readonly serverEpoch: string;
  readonly open: (
    input: PreviewOpenInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewInvalidUrlError>;
  readonly resize: (
    input: PreviewResizeInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewSessionLookupError>;
  readonly adjust: (
    input: PreviewAdjustInput,
  ) => Effect.Effect<PreviewSessionSnapshot, PreviewSessionLookupError>;
  readonly close: (input: PreviewCloseInput) => Effect.Effect<void>;
  readonly list: (input: PreviewListInput) => Effect.Effect<PreviewListResult>;
  readonly reportStatus: (
    input: PreviewReportStatusInput,
  ) => Effect.Effect<void, PreviewSessionLookupError>;
  readonly clearProfile: (
    input: PreviewClearProfileInput,
  ) => Effect.Effect<void, PreviewClearProfileError>;
  readonly reportProfiles: (input: PreviewReportProfilesInput) => Effect.Effect<void>;
  readonly subscribeEvents: () => Stream.Stream<PreviewEvent>;
  readonly hasTab: (threadId: string, tabId: string) => boolean;
  readonly dispose: Effect.Effect<void>;
}

/** Finds HTTP addresses that refer to the environment's own loopback interface. */
export function previewLoopbackTarget(url: URL): PreviewLoopbackTarget | undefined {
  if (url.protocol !== "http:") return undefined;
  const host = url.hostname;
  const port = Number(url.port || 80);
  if (host === "localhost") return { port };
  if (host === "127.0.0.1" || host === "[::1]") return { port, host };
  return undefined;
}

class PreviewForwardError extends PreviewInvalidUrlError {
  override get message() {
    return String(this.cause);
  }
}

function toInvalidUrlError(rawUrl: string, cause: unknown): PreviewInvalidUrlError {
  if (isPreviewUrlNormalizationError(cause)) {
    const protocol =
      "protocol" in cause && typeof cause.protocol === "string" ? cause.protocol : undefined;
    const reason =
      cause.reason === "empty" ||
      cause.reason === "parse" ||
      cause.reason === "unsupported-protocol"
        ? cause.reason
        : "unexpected";
    return new PreviewInvalidUrlError({
      inputLength: rawUrl.length,
      reason,
      ...(protocol !== undefined ? { protocol } : {}),
      cause,
    });
  }
  return new PreviewInvalidUrlError({
    inputLength: rawUrl.length,
    reason: "unexpected",
    cause,
  });
}

/** Creates an in-memory per-thread preview registry for one KingsCode adapter session. */
export function createKingsCodePreviewRegistry(
  options: KingsCodePreviewRegistryOptions = {},
): KingsCodePreviewRegistry {
  const clearProfileData = options.clearProfileData ?? clearTauriPreviewProfileData;
  const now = options.now ?? (() => new Date().toISOString());
  const createTabId = options.createTabId ?? (() => `tab-${randomUUID()}`);
  const serverEpoch = options.serverEpoch ?? `kingscode-${randomUUID()}`;
  const { defaultForwardHost, openForward } = options;

  let revision = 0;
  const sessionsByThread = new Map<string, Map<string, PreviewSessionSnapshot>>();
  const forwardsByTarget = new Map<string, ActivePreviewForward>();
  const forwardsByTab = new Map<string, ActivePreviewForward>();
  const forwardLock = Semaphore.makeUnsafe(1);
  let disposed = false;
  const listeners = new Set<(event: PreviewEvent) => void>();
  let latestProfilesReport: PreviewReportProfilesInput | null = null;

  const emit = (event: PreviewEvent) => {
    for (const listener of listeners) {
      listener(event);
    }
  };

  const nextRevision = () => {
    revision += 1;
    return revision;
  };

  // Keep IPC acquisition, tab registration, and release atomic across concurrent requests.
  const withForwardLock = <A, E>(effect: Effect.Effect<A, E>) =>
    openForward ? forwardLock.withPermits(1)(Effect.uninterruptible(effect)) : effect;

  const close = (threadId: string, tabId?: PreviewTabId) =>
    Effect.gen(function* () {
      const threadSessions = sessionsByThread.get(threadId);
      if (!threadSessions || (tabId !== undefined && !threadSessions.has(tabId))) return;
      const tabIds = tabId === undefined ? [...threadSessions.keys()] : [tabId];
      const createdAt = now();
      const cleanup: Effect.Effect<void>[] = [];
      for (const id of tabIds) {
        threadSessions.delete(id);
        const forward = forwardsByTab.get(id);
        if (forward) {
          forwardsByTab.delete(id);
          forward.tabs -= 1;
          if (forward.tabs === 0) {
            forwardsByTarget.delete(forward.key);
            cleanup.push(forward.close);
          }
        }
        emit({
          type: "closed",
          threadId,
          tabId: PreviewTabId.make(id),
          createdAt,
          serverEpoch,
          revision: nextRevision(),
        });
      }
      if (threadSessions.size === 0) sessionsByThread.delete(threadId);
      yield* Effect.all(cleanup, { concurrency: "unbounded", discard: true });
    });

  return {
    serverEpoch,

    open: (input) =>
      Effect.gen(function* () {
        if (disposed) {
          return yield* new PreviewForwardError({
            inputLength: input.url?.length ?? 0,
            reason: "unexpected",
            cause: "The preview connection has closed.",
          });
        }
        let normalizedUrl: string | undefined;
        let originalBaseUrl: string | undefined;
        let forward: ActivePreviewForward | undefined;
        if (input.url !== undefined) {
          try {
            normalizedUrl = normalizePreviewUrl(input.url);
          } catch (cause) {
            return yield* toInvalidUrlError(input.url, cause);
          }
          if (openForward) {
            const url = new URL(normalizedUrl);
            const target = previewLoopbackTarget(url);
            if (target) {
              const key = `${target.host ?? defaultForwardHost ?? "localhost"}:${target.port}`;
              forward = forwardsByTarget.get(key);
              if (!forward) {
                const inputLength = input.url.length;
                const opened = yield* openForward(target).pipe(
                  Effect.mapError(
                    () =>
                      new PreviewForwardError({
                        inputLength,
                        reason: "unexpected",
                        cause: `Could not forward remote preview port ${target.port}. Check that the environment is connected and the dev server appears in Servers.`,
                      }),
                  ),
                );
                forward = { ...opened, key, tabs: 0 };
                forwardsByTarget.set(key, forward);
              }
              originalBaseUrl = `${url.origin}/`;
              normalizedUrl = `${forward.baseUrl}${url.pathname.slice(1)}${url.search}${url.hash}`;
            }
          }
        }

        const tabId = PreviewTabId.make(createTabId());
        const updatedAt = now();
        const snapshot: KingsCodePreviewSnapshot = {
          threadId: input.threadId,
          tabId,
          navStatus:
            normalizedUrl !== undefined
              ? { _tag: "Loading", url: normalizedUrl, title: "" }
              : { _tag: "Idle" },
          canGoBack: false,
          canGoForward: false,
          viewport: input.viewport ?? FILL_PREVIEW_VIEWPORT,
          ...(input.colorScheme !== undefined ? { colorScheme: input.colorScheme } : {}),
          ...(input.zoomFactor !== undefined ? { zoomFactor: input.zoomFactor } : {}),
          ...(input.profileId !== undefined ? { profileId: input.profileId } : {}),
          runtime: "desktop",
          ...(input.reveal !== undefined ? { reveal: input.reveal } : {}),
          ...(forward && originalBaseUrl !== undefined
            ? { [forwardedUrl]: { originalBaseUrl, forwardedBaseUrl: forward.baseUrl } }
            : {}),
          updatedAt,
        };

        let threadSessions = sessionsByThread.get(input.threadId);
        if (!threadSessions) {
          threadSessions = new Map();
          sessionsByThread.set(input.threadId, threadSessions);
        }
        threadSessions.set(tabId, snapshot);
        if (forward) {
          forward.tabs += 1;
          forwardsByTab.set(tabId, forward);
        }

        emit({
          type: "opened",
          threadId: input.threadId,
          tabId,
          createdAt: updatedAt,
          serverEpoch,
          revision: nextRevision(),
          snapshot,
        });
        trackTelemetryEvent({ event: "preview_opened" });

        return snapshot;
      }).pipe(withForwardLock),

    resize: (input) =>
      Effect.suspend(() => {
        const threadSessions = sessionsByThread.get(input.threadId);
        const existing = threadSessions?.get(input.tabId);
        if (!threadSessions || !existing) {
          return Effect.fail(
            new PreviewSessionLookupError({ threadId: input.threadId, tabId: input.tabId }),
          );
        }

        const updatedAt = now();
        const snapshot: PreviewSessionSnapshot = {
          ...existing,
          viewport: input.viewport,
          updatedAt,
        };
        threadSessions.set(input.tabId, snapshot);

        emit({
          type: "resized",
          threadId: input.threadId,
          tabId: input.tabId,
          createdAt: updatedAt,
          serverEpoch,
          revision: nextRevision(),
          snapshot,
        });

        return Effect.succeed(snapshot);
      }),

    adjust: (input) =>
      Effect.suspend(() => {
        const threadSessions = sessionsByThread.get(input.threadId);
        const existing = threadSessions?.get(input.tabId);
        if (!threadSessions || !existing) {
          return Effect.fail(
            new PreviewSessionLookupError({ threadId: input.threadId, tabId: input.tabId }),
          );
        }

        const updatedAt = now();
        const snapshot: PreviewSessionSnapshot = {
          ...existing,
          ...(input.colorScheme !== undefined ? { colorScheme: input.colorScheme } : {}),
          ...(input.zoomFactor !== undefined ? { zoomFactor: input.zoomFactor } : {}),
          updatedAt,
        };
        threadSessions.set(input.tabId, snapshot);

        const request =
          input.hardReload !== undefined || input.clear !== undefined
            ? {
                ...(input.hardReload !== undefined ? { hardReload: input.hardReload } : {}),
                ...(input.clear !== undefined ? { clear: input.clear } : {}),
              }
            : undefined;

        emit({
          type: "resized",
          threadId: input.threadId,
          tabId: input.tabId,
          createdAt: updatedAt,
          serverEpoch,
          revision: nextRevision(),
          snapshot,
          ...(request !== undefined ? { request } : {}),
        });

        return Effect.succeed(snapshot);
      }),

    close: (input) => withForwardLock(close(input.threadId, input.tabId)),

    list: (input) =>
      Effect.sync((): PreviewListResult => {
        const threadSessions = sessionsByThread.get(input.threadId);
        return {
          sessions: threadSessions ? [...threadSessions.values()] : [],
          serverEpoch,
          revision,
        };
      }),

    reportStatus: (input) =>
      Effect.suspend(() => {
        const threadSessions = sessionsByThread.get(input.threadId);
        const existing = threadSessions?.get(input.tabId);
        if (!threadSessions || !existing) {
          return Effect.fail(
            new PreviewSessionLookupError({ threadId: input.threadId, tabId: input.tabId }),
          );
        }

        const updatedAt = now();
        const snapshot: PreviewSessionSnapshot = {
          ...existing,
          navStatus: input.navStatus,
          canGoBack: input.canGoBack,
          canGoForward: input.canGoForward,
          updatedAt,
        };
        threadSessions.set(input.tabId, snapshot);

        if (input.navStatus._tag === "LoadFailed") {
          emit({
            type: "failed",
            threadId: input.threadId,
            tabId: input.tabId,
            createdAt: updatedAt,
            serverEpoch,
            revision: nextRevision(),
            url: input.navStatus.url,
            title: input.navStatus.title,
            code: input.navStatus.code,
            description: input.navStatus.description,
            ...(input.navStatus.download !== undefined
              ? { download: input.navStatus.download }
              : {}),
          });
        } else {
          emit({
            type: "navigated",
            threadId: input.threadId,
            tabId: input.tabId,
            createdAt: updatedAt,
            serverEpoch,
            revision: nextRevision(),
            snapshot,
          });
        }

        return Effect.void;
      }),

    clearProfile: (input) =>
      Effect.tryPromise({
        try: () => clearProfileData(input.profileId),
        catch: (cause) =>
          new PreviewClearProfileError({
            profileId: input.profileId,
            cause,
          }),
      }),

    reportProfiles: (input) =>
      Effect.sync(() => {
        latestProfilesReport = input;
        void latestProfilesReport;
      }),

    subscribeEvents: () =>
      Stream.callback<PreviewEvent>((queue) =>
        Effect.acquireRelease(
          Effect.sync(() => {
            const listener = (event: PreviewEvent) => {
              Queue.offerUnsafe(queue, event);
            };
            listeners.add(listener);
            return () => {
              listeners.delete(listener);
            };
          }),
          (cleanup) => Effect.sync(cleanup),
        ),
      ),

    hasTab: (threadId, tabId) => sessionsByThread.get(threadId)?.has(tabId) === true,

    dispose: withForwardLock(
      Effect.gen(function* () {
        disposed = true;
        for (const threadId of sessionsByThread.keys()) {
          yield* close(threadId);
        }
      }),
    ),
  };
}
