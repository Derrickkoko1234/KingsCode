import {
  OrchestrationProjectShell,
  OrchestrationV2AppThreadJson,
  OrchestrationV2ProjectedTurnItemJson,
  OrchestrationV2ThreadShellJson,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
} from "@t3tools/contracts";
import { sentMessageFromToolItem } from "@t3tools/shared/toolOutput";
import * as Schema from "effect/Schema";
import * as Struct from "effect/Struct";

/** Bump when the persisted snapshot format changes. The cache can be rebuilt from live data. */
export const OFFLINE_SCHEMA_VERSION = 1;
/** Bound disk use across all machines while covering the user's recently opened threads. */
export const OFFLINE_THREAD_LIMIT = 20;
/** Keep the newest part of the loaded timeline, even if the reader paged much further back. */
export const OFFLINE_ITEM_LIMIT = 64;
const MAX_TEXT_LENGTH = 4_096;

const OfflineShell = Schema.Struct({
  projects: Schema.Array(OrchestrationProjectShell.mapFields(Struct.pick(["id", "title"]))),
  threads: Schema.Array(
    OrchestrationV2ThreadShellJson.mapFields((fields) => ({
      ...Struct.pick(fields, [
        "id",
        "title",
        "projectId",
        "archivedAt",
        "deletedAt",
        "updatedAt",
        "lineage",
        "delegatedFrom",
        "status",
        "activityRunStatus",
        "pendingRuntimeRequest",
        "lastErrorClass",
        "unsettledAt",
        "snoozedAt",
        "snoozedUntil",
        "pinnedAt",
        "pinOrderKey",
        "activeOrderKey",
        "pendingGuestMessageCount",
        "latestRunCompletedAt",
        "latestUserAuthoredMessageAt",
        "latestRunRequestedAt",
      ]),
      // Older caches predate desktop-style inbox placement.
      createdAt: Schema.optional(fields.createdAt),
      settledAt: Schema.optional(fields.settledAt),
      settledOverride: Schema.optional(fields.settledOverride),
    })),
  ),
});
/** The shell fields used by the Inbox and Workspaces browsers. */
export type OfflineShell = typeof OfflineShell.Type;

const OfflineThread = Schema.Struct({
  thread: OrchestrationV2AppThreadJson.mapFields(
    Struct.pick(["id", "title", "projectId", "branch"]),
  ),
  items: Schema.Array(OrchestrationV2ProjectedTurnItemJson).check(
    Schema.isMaxLength(OFFLINE_ITEM_LIMIT),
  ),
});
/** Thread header metadata and the bounded, display-only window. */
export type OfflineThread = typeof OfflineThread.Type;

/** The wall-clock time at which the snapshot was received, independent of entity timestamps. */
export interface OfflineSnapshot<Data> {
  readonly data: Data;
  readonly updatedAtMs: number;
}

/** The SQLite fields needed to validate and decode a snapshot. */
export interface OfflineSnapshotRow {
  readonly version: number;
  readonly payload: string;
  readonly updatedAtMs: number;
}

/** The key and last open time used for global least-recently-opened eviction. */
export interface OfflineThreadAccess {
  readonly environmentId: string;
  readonly threadId: string;
  readonly openedAtMs: number;
}

/** A complete live shell replaces its cached counterpart, including an empty live shell. */
export function selectOfflineSnapshot<Data>(
  live: Data | undefined,
  cached: OfflineSnapshot<Data> | undefined,
) {
  return live !== undefined
    ? { data: live, cachedAtMs: undefined }
    : {
        data: cached?.data,
        cachedAtMs: cached?.updatedAtMs,
      };
}

/** Returns eviction candidates by open time, independent of background stream activity. */
export function offlineThreadEvictions(threads: readonly OfflineThreadAccess[]) {
  return [...threads]
    .sort((left, right) => right.openedAtMs - left.openedAtMs)
    .slice(OFFLINE_THREAD_LIMIT);
}

function displayText(text: string, limit = MAX_TEXT_LENGTH) {
  // Free-form messages can quote daemon URLs. Strip recognized capabilities before truncating.
  const redacted = text.replace(
    /(?:https?:\/\/[^\s<>"'`()[\]]*)?\/api\/(?:assets|attachments\/upload|preview-proxy|preview-tunnel)\/[^\s<>"'`()[\]]*|(?:[#?&](?:token|access_token)=)[^\s<>"'`()[\]]+|\b[a-f0-9]{64}\b/gi,
    "[redacted]",
  );
  return redacted.length > limit ? `${redacted.slice(0, limit)}…` : redacted;
}

function displayItem(item: OrchestrationV2TurnItem): OrchestrationV2TurnItem | undefined {
  const base = {
    id: item.id,
    threadId: item.threadId,
    runId: item.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: item.ordinal,
    status: item.status,
    title: null,
    startedAt: null,
    completedAt: null,
    updatedAt: item.updatedAt,
  };
  // Build items from an allowlist to keep attachments, request bodies and opaque tool I/O off disk.
  switch (item.type) {
    case "user_message":
      return {
        ...base,
        type: item.type,
        messageId: item.messageId,
        text: displayText(item.text),
        createdBy: item.createdBy,
        creationSource: item.creationSource,
        inputIntent: item.inputIntent,
        attachments: [],
      };
    case "assistant_message":
      return {
        ...base,
        type: item.type,
        messageId: item.messageId,
        text: displayText(item.text),
        streaming: false,
      };
    case "proposed_plan":
      return {
        ...base,
        type: item.type,
        planId: item.planId,
        markdown: displayText(item.markdown),
        streaming: false,
      };
    case "todo_list":
      return {
        ...base,
        type: item.type,
        planId: item.planId,
        steps: item.steps
          .slice(0, 16)
          .map(({ id, text, status }) => ({ id, text: displayText(text, 256), status })),
        explanation: item.explanation && displayText(item.explanation, 256),
      };
    case "system_notice":
      return { ...base, type: item.type, message: displayText(item.message), level: item.level };
    case "error":
      return {
        ...base,
        type: "system_notice",
        message: displayText(item.failure.message),
        level: "error",
      };
    case "command_execution":
      return { ...base, type: item.type, input: "" };
    case "file_change":
      return { ...base, type: item.type, fileName: displayText(item.fileName, 256) };
    case "file_search":
    case "web_search":
      return { ...base, type: item.type };
    case "dynamic_tool": {
      const message = sentMessageFromToolItem(item);
      return message === undefined
        ? {
            ...base,
            type: item.type,
            toolName: item.toolName && displayText(item.toolName, 256),
            input: null,
          }
        : { ...base, type: "system_notice", message: displayText(message), level: "info" };
    }
    default:
      return undefined;
  }
}

/** Encodes only browser fields from the latest shell. The contract picks discard extra fields. */
export function encodeOfflineShell(shell: OfflineShell): string {
  return JSON.stringify(
    Schema.encodeSync(OfflineShell)({
      projects: shell.projects.map(({ id, title }) => ({ id, title: displayText(title, 256) })),
      threads: shell.threads.map((thread) => ({
        ...thread,
        title: displayText(thread.title, 256),
        delegatedFrom: thread.delegatedFrom && {
          ...thread.delegatedFrom,
          title: displayText(thread.delegatedFrom.title, 256),
        },
      })),
    }),
  );
}

/** Encodes the newest visible items without persisting cursors, request state or tool payloads. */
export function encodeOfflineThread(
  projection: Pick<OrchestrationV2ThreadProjection, "visibleTurnItems"> & {
    readonly thread: OfflineThread["thread"];
  },
): string {
  const { id, projectId, title, branch } = projection.thread;
  return JSON.stringify(
    Schema.encodeSync(OfflineThread)({
      thread: {
        id,
        projectId,
        title: displayText(title, 256),
        branch: branch && displayText(branch, 256),
      },
      items: projection.visibleTurnItems.slice(-OFFLINE_ITEM_LIMIT).flatMap((row) => {
        const item = displayItem(row.item);
        return item ? [{ ...row, item }] : [];
      }),
    }),
  );
}

function decodeSnapshot<Data>(row: OfflineSnapshotRow, decode: (payload: unknown) => Data) {
  if (
    row.version !== OFFLINE_SCHEMA_VERSION ||
    !Number.isSafeInteger(row.updatedAtMs) ||
    row.updatedAtMs < 0
  ) {
    return undefined;
  }
  try {
    return { data: decode(JSON.parse(row.payload)), updatedAtMs: row.updatedAtMs };
  } catch {
    return undefined;
  }
}

/** Validates SQLite shell JSON and revives contract timestamps for Inbox sorting. */
export function decodeOfflineShell(
  row: OfflineSnapshotRow,
): OfflineSnapshot<OfflineShell> | undefined {
  return decodeSnapshot(row, Schema.decodeUnknownSync(OfflineShell));
}

/** Validates SQLite thread JSON and confirms the payload belongs to the requested thread. */
export function decodeOfflineThread(
  row: OfflineSnapshotRow,
  threadId: string,
): OfflineSnapshot<OfflineThread> | undefined {
  const snapshot = decodeSnapshot(row, Schema.decodeUnknownSync(OfflineThread));
  return snapshot?.data.thread.id === threadId ? snapshot : undefined;
}
