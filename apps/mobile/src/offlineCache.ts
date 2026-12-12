import { openDatabaseAsync, type SQLiteDatabase } from "expo-sqlite";
import type { OrchestrationV2ThreadProjection } from "@t3tools/contracts";

import {
  decodeOfflineShell,
  decodeOfflineThread,
  encodeOfflineShell,
  encodeOfflineThread,
  OFFLINE_SCHEMA_VERSION,
  offlineThreadEvictions,
  type OfflineShell,
  type OfflineSnapshot,
  type OfflineSnapshotRow,
  type OfflineThreadAccess,
} from "./offlineSnapshots.ts";

const WRITE_INTERVAL_MS = 1_000;
const SHELL_KEY = "";
const pendingWrites = new Map<
  string,
  {
    readonly environmentId: string;
    readonly write: (database: SQLiteDatabase) => Promise<void>;
  }
>();
const forgetting = new Set<string>();
let writeTimer: ReturnType<typeof setTimeout> | undefined;
let databasePromise: Promise<SQLiteDatabase> | undefined;
let operations: Promise<unknown> = Promise.resolve();

async function openCache() {
  const database = await openDatabaseAsync("kingscode-offline.db");
  try {
    await database.execAsync(`
      PRAGMA secure_delete = ON;
      CREATE TABLE IF NOT EXISTS offline_snapshots (
        environment_id TEXT NOT NULL,
        thread_id TEXT NOT NULL,
        version INTEGER NOT NULL,
        updated_at_ms INTEGER NOT NULL,
        opened_at_ms INTEGER NOT NULL,
        payload TEXT NOT NULL,
        PRIMARY KEY (environment_id, thread_id)
      );
    `);
    await database.runAsync(
      "DELETE FROM offline_snapshots WHERE version <> ?",
      OFFLINE_SCHEMA_VERSION,
    );
    return database;
  } catch (error) {
    await database.closeAsync().catch(() => {});
    throw error;
  }
}

function enqueue<Result>(
  operation: (database: SQLiteDatabase) => Promise<Result>,
): Promise<Result> {
  // Serialize reads, transactions and deletes so a flushed write cannot resurrect a removed row.
  const result = operations.then(async () => {
    databasePromise ??= openCache().catch((error: unknown) => {
      databasePromise = undefined;
      throw error;
    });
    return operation(await databasePromise);
  });
  operations = result.catch(() => {});
  return result;
}

async function insertSnapshot(
  database: SQLiteDatabase,
  { environmentId, threadId, openedAtMs }: OfflineThreadAccess,
  updatedAtMs: number,
  payload: string,
) {
  await database.runAsync(
    `
    INSERT INTO offline_snapshots (environment_id, thread_id, version, updated_at_ms, opened_at_ms, payload)
    VALUES (?, ?, ?, ?, ?, ?)
    ON CONFLICT (environment_id, thread_id) DO UPDATE SET
      version = excluded.version,
      updated_at_ms = excluded.updated_at_ms,
      opened_at_ms = MAX(offline_snapshots.opened_at_ms, excluded.opened_at_ms),
      payload = excluded.payload
  `,
    environmentId,
    threadId,
    OFFLINE_SCHEMA_VERSION,
    updatedAtMs,
    openedAtMs,
    payload,
  );
}

function deleteSnapshot(database: SQLiteDatabase, environmentId: string, threadId: string) {
  return database.runAsync(
    "DELETE FROM offline_snapshots WHERE environment_id = ? AND thread_id = ?",
    environmentId,
    threadId,
  );
}

function snapshotKey(environmentId: string, threadId: string) {
  return JSON.stringify([environmentId, threadId]);
}

function scheduleWrite(
  environmentId: string,
  threadId: string,
  write: (database: SQLiteDatabase) => Promise<void>,
) {
  if (forgetting.has(environmentId)) return;
  pendingWrites.set(snapshotKey(environmentId, threadId), { environmentId, write });
  // A trailing throttle also checkpoints a stream that keeps emitting without a quiet period.
  writeTimer ??= setTimeout(flushOfflineWrites, WRITE_INTERVAL_MS);
}

/** Writes the latest queued snapshot per key, including when the app enters the background. */
export function flushOfflineWrites() {
  clearTimeout(writeTimer);
  writeTimer = undefined;
  for (const { write } of pendingWrites.values()) void enqueue(write).catch(() => {});
  pendingWrites.clear();
}

/** Loads the cached browser shell for each machine before its live watcher starts. */
export function readOfflineShells() {
  return enqueue(async (database) => {
    const rows = await database.getAllAsync<OfflineSnapshotRow & { environmentId: string }>(
      `
      SELECT environment_id AS environmentId, version, payload, updated_at_ms AS updatedAtMs
      FROM offline_snapshots WHERE thread_id = ?
    `,
      SHELL_KEY,
    );
    const shells = new Map<string, OfflineSnapshot<OfflineShell>>();
    for (const row of rows) {
      const shell = decodeOfflineShell(row);
      if (shell) shells.set(row.environmentId, shell);
      else await deleteSnapshot(database, row.environmentId, SHELL_KEY);
    }
    return shells;
  }).catch(() => new Map<string, OfflineSnapshot<OfflineShell>>());
}

/** Saves a live machine shell for Inbox and Workspaces after the write interval. */
export function cacheOfflineShell(environmentId: string, snapshot: OfflineSnapshot<OfflineShell>) {
  scheduleWrite(environmentId, SHELL_KEY, (database) =>
    insertSnapshot(
      database,
      { environmentId, threadId: SHELL_KEY, openedAtMs: 0 },
      snapshot.updatedAtMs,
      encodeOfflineShell(snapshot.data),
    ),
  );
}

/** Loads a single thread on demand and records when the user opened it for eviction. */
export function readOfflineThread({ environmentId, threadId, openedAtMs }: OfflineThreadAccess) {
  // A quick reopen can happen before the previous screen's trailing write has run.
  const key = snapshotKey(environmentId, threadId);
  const pending = pendingWrites.get(key);
  if (pending) {
    pendingWrites.delete(key);
    void enqueue(pending.write).catch(() => {});
  }
  return enqueue(async (database) => {
    const row = await database.getFirstAsync<OfflineSnapshotRow>(
      `
      SELECT version, payload, updated_at_ms AS updatedAtMs
      FROM offline_snapshots WHERE environment_id = ? AND thread_id = ?
    `,
      environmentId,
      threadId,
    );
    if (!row) return undefined;
    const thread = decodeOfflineThread(row, threadId);
    if (!thread) {
      await deleteSnapshot(database, environmentId, threadId);
      return undefined;
    }
    await database.runAsync(
      `
      UPDATE offline_snapshots SET opened_at_ms = MAX(opened_at_ms, ?)
      WHERE environment_id = ? AND thread_id = ?
    `,
      openedAtMs,
      environmentId,
      threadId,
    );
    return thread;
  }).catch(() => undefined);
}

/** Saves a loaded timeline and evicts the least recently opened threads in the same transaction. */
export function cacheOfflineThread(
  access: OfflineThreadAccess,
  projection: OrchestrationV2ThreadProjection,
  updatedAtMs: number,
) {
  scheduleWrite(access.environmentId, access.threadId, async (database) => {
    const payload = encodeOfflineThread(projection);
    await database.withTransactionAsync(async () => {
      await insertSnapshot(database, access, updatedAtMs, payload);
      const threads = await database.getAllAsync<OfflineThreadAccess>(
        `
        SELECT environment_id AS environmentId, thread_id AS threadId, opened_at_ms AS openedAtMs
        FROM offline_snapshots WHERE thread_id <> ?
      `,
        SHELL_KEY,
      );
      for (const { environmentId, threadId } of offlineThreadEvictions(threads)) {
        await deleteSnapshot(database, environmentId, threadId);
      }
    });
  });
}

/** Removes the cached timeline when a live watcher confirms the thread is gone. */
export function removeOfflineThread(environmentId: string, threadId: string) {
  pendingWrites.delete(snapshotKey(environmentId, threadId));
  return enqueue(async (database) => {
    await deleteSnapshot(database, environmentId, threadId);
  });
}

/** Clears a machine's snapshots before forgetting it, blocking writes until unpair finishes. */
export async function forgetOfflineEnvironment(environmentId: string, forget: () => Promise<void>) {
  forgetting.add(environmentId);
  try {
    for (const [key, pending] of pendingWrites) {
      if (pending.environmentId === environmentId) pendingWrites.delete(key);
    }
    await enqueue(async (database) => {
      await database.runAsync(
        "DELETE FROM offline_snapshots WHERE environment_id = ?",
        environmentId,
      );
    });
    await forget();
  } finally {
    forgetting.delete(environmentId);
  }
}

/** Clears all persisted and queued snapshots. New live updates can populate the cache again. */
export function clearOfflineCache() {
  clearTimeout(writeTimer);
  writeTimer = undefined;
  pendingWrites.clear();
  return enqueue(async (database) => {
    await database.runAsync("DELETE FROM offline_snapshots");
  });
}
