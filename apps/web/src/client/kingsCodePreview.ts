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
import * as Stream from "effect/Stream";

import { clearTauriPreviewProfileData } from "~/bridge/tauriPreviewBridge";
import { randomUUID } from "~/lib/utils";
import { trackTelemetryEvent } from "./telemetryClient";

export interface KingsCodePreviewRegistryOptions {
  readonly clearProfileData?: (profileId: string) => Promise<void>;
  readonly now?: () => string;
  readonly createTabId?: () => string;
  readonly serverEpoch?: string;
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
  readonly closeThread: (threadId: string) => void;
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

  let revision = 0;
  const sessionsByThread = new Map<string, Map<string, PreviewSessionSnapshot>>();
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

  const closeThreadInternal = (threadId: string) => {
    const threadSessions = sessionsByThread.get(threadId);
    if (!threadSessions || threadSessions.size === 0) return;
    const tabIds = [...threadSessions.keys()];
    sessionsByThread.delete(threadId);
    const createdAt = now();
    for (const tabId of tabIds) {
      emit({
        type: "closed",
        threadId,
        tabId: PreviewTabId.make(tabId),
        createdAt,
        serverEpoch,
        revision: nextRevision(),
      });
    }
  };

  return {
    serverEpoch,

    open: (input) =>
      Effect.suspend(() => {
        let normalizedUrl: string | undefined;
        if (input.url !== undefined) {
          try {
            normalizedUrl = normalizePreviewUrl(input.url);
          } catch (cause) {
            return Effect.fail(toInvalidUrlError(input.url, cause));
          }
        }

        const tabId = PreviewTabId.make(createTabId());
        const updatedAt = now();
        const snapshot: PreviewSessionSnapshot = {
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
          updatedAt,
        };

        let threadSessions = sessionsByThread.get(input.threadId);
        if (!threadSessions) {
          threadSessions = new Map();
          sessionsByThread.set(input.threadId, threadSessions);
        }
        threadSessions.set(tabId, snapshot);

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

        return Effect.succeed(snapshot);
      }),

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

    close: (input) =>
      Effect.sync(() => {
        if (input.tabId === undefined) {
          closeThreadInternal(input.threadId);
          return;
        }
        const threadSessions = sessionsByThread.get(input.threadId);
        if (!threadSessions || !threadSessions.delete(input.tabId)) {
          return;
        }
        if (threadSessions.size === 0) {
          sessionsByThread.delete(input.threadId);
        }
        emit({
          type: "closed",
          threadId: input.threadId,
          tabId: input.tabId,
          createdAt: now(),
          serverEpoch,
          revision: nextRevision(),
        });
      }),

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

    closeThread: closeThreadInternal,
  };
}
