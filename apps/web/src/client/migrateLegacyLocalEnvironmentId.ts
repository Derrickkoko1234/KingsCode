/**
 * One-time, idempotent migration rewriting persisted UI state from the legacy
 * `"kingscode-local"` environment identifier to the daemon's real persisted UUID.
 *
 * Covers `localStorage` keys/values (drafts, layout/panel state, connection catalog,
 * selected environment, routing grants, theme markers), IndexedDB caches
 * (`t3code:connection-runtime`, `t3code:project-favicons`, `t3code:browser-history:v1`),
 * route hashes (`#/<environmentId>/<threadId>`), and incoming native notification payloads.
 */
import type { NotificationClickPayload } from "../bridge/nativeNotifications";

const LEGACY_LOCAL_ENVIRONMENT_ID = "kingscode-local";

export const LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY = "kingscode:migrated-local-env-id:v1";

const INDEXED_DB_NAMES = [
  "t3code:connection-runtime",
  "t3code:project-favicons",
  "t3code:browser-history:v1",
] as const;

export interface LegacyMigrationLocationLike {
  hash: string;
  readonly pathname: string;
  readonly search: string;
}

export interface LegacyMigrationHistoryLike {
  replaceState(data: unknown, unused: string, url?: string | URL | null): void;
}

export interface MigrateLegacyLocalEnvironmentOptions {
  readonly storage?: Storage | null;
  readonly indexedDb?: IDBFactory | null;
  readonly location?: LegacyMigrationLocationLike | null;
  readonly history?: LegacyMigrationHistoryLike | null;
}

export interface LegacyLocalEnvironmentMigrationResult {
  readonly migratedStorage: boolean;
  readonly migratedIndexedDb: boolean;
  readonly migratedLocation: boolean;
  readonly alreadyMigrated: boolean;
}

/**
 * Rewrites a structured identifier/key string (`kingscode-local`, `kingscode-local:...`,
 * `...:kingscode-local`, `...:kingscode-local:...`, `kingscode-local/...`).
 * Leaves free-form prose untouched so user prompts mentioning `"kingscode-local"` are preserved.
 */
export function rewriteLegacyIdentifier(value: string, newEnvironmentId: string): string {
  if (!value.includes(LEGACY_LOCAL_ENVIRONMENT_ID)) {
    return value;
  }
  if (value === LEGACY_LOCAL_ENVIRONMENT_ID) {
    return newEnvironmentId;
  }
  if (value.startsWith(`${LEGACY_LOCAL_ENVIRONMENT_ID}:`)) {
    return `${newEnvironmentId}${value.slice(LEGACY_LOCAL_ENVIRONMENT_ID.length)}`;
  }
  if (value.startsWith(`${LEGACY_LOCAL_ENVIRONMENT_ID}/`)) {
    return `${newEnvironmentId}${value.slice(LEGACY_LOCAL_ENVIRONMENT_ID.length)}`;
  }
  if (value.endsWith(`:${LEGACY_LOCAL_ENVIRONMENT_ID}`)) {
    return `${value.slice(0, -LEGACY_LOCAL_ENVIRONMENT_ID.length)}${newEnvironmentId}`;
  }
  const middleToken = `:${LEGACY_LOCAL_ENVIRONMENT_ID}:`;
  if (value.includes(middleToken)) {
    return value.replaceAll(middleToken, `:${newEnvironmentId}:`);
  }
  return value;
}

/** Rewrites exact path segments matching `kingscode-local` inside a route path or hash. */
export function rewriteLegacyRoutePath(path: string, newEnvironmentId: string): string {
  if (!path.includes(LEGACY_LOCAL_ENVIRONMENT_ID)) {
    return path;
  }
  const encodedNewId = encodeURIComponent(newEnvironmentId);
  const queryIndex = path.indexOf("?");
  const pathname = queryIndex === -1 ? path : path.slice(0, queryIndex);
  const query = queryIndex === -1 ? "" : path.slice(queryIndex);
  const segments = pathname.split("/");
  let changed = false;
  const nextSegments = segments.map((segment) => {
    if (segment === LEGACY_LOCAL_ENVIRONMENT_ID) {
      changed = true;
      return encodedNewId;
    }
    return segment;
  });
  return changed ? `${nextSegments.join("/")}${query}` : path;
}

/** Rewrites a hash fragment (`#/kingscode-local/...`) to use `newEnvironmentId`. */
export function rewriteLegacyRouteHash(hash: string, newEnvironmentId: string): string {
  if (!hash.startsWith("#") || !hash.includes(LEGACY_LOCAL_ENVIRONMENT_ID)) {
    return hash;
  }
  return `#${rewriteLegacyRoutePath(hash.slice(1), newEnvironmentId)}`;
}

/** Rewrites a native notification click payload whose environment id or tag used `kingscode-local`. */
export function rewriteLegacyNotificationClickPayload(
  payload: NotificationClickPayload,
  localEnvironmentId: string | null,
): NotificationClickPayload {
  if (
    !localEnvironmentId ||
    localEnvironmentId.trim().length === 0 ||
    localEnvironmentId === LEGACY_LOCAL_ENVIRONMENT_ID
  ) {
    return payload;
  }
  const nextEnvironmentId =
    payload.environmentId === LEGACY_LOCAL_ENVIRONMENT_ID
      ? localEnvironmentId
      : payload.environmentId;
  const nextTag =
    typeof payload.tag === "string"
      ? rewriteLegacyIdentifier(payload.tag, localEnvironmentId)
      : payload.tag;
  if (nextEnvironmentId === payload.environmentId && nextTag === payload.tag) {
    return payload;
  }
  return {
    ...payload,
    ...(nextEnvironmentId !== undefined ? { environmentId: nextEnvironmentId } : {}),
    ...(nextTag !== undefined ? { tag: nextTag } : {}),
  };
}

function rewriteStringValue(value: string, newEnvironmentId: string): string {
  if (!value.includes(LEGACY_LOCAL_ENVIRONMENT_ID)) {
    return value;
  }
  if (value.startsWith("#/")) {
    return rewriteLegacyRouteHash(value, newEnvironmentId);
  }
  if (value.startsWith("/")) {
    return rewriteLegacyRoutePath(value, newEnvironmentId);
  }
  const trimmed = value.trim();
  if (
    (trimmed.startsWith("{") && trimmed.endsWith("}")) ||
    (trimmed.startsWith("[") && trimmed.endsWith("]"))
  ) {
    const rewrittenJson = rewriteJsonString(value, newEnvironmentId);
    if (rewrittenJson !== null) {
      return rewrittenJson;
    }
  }
  return rewriteLegacyIdentifier(value, newEnvironmentId);
}

function rewriteStructuredValue(
  value: unknown,
  newEnvironmentId: string,
): { readonly value: unknown; readonly changed: boolean } {
  if (typeof value === "string") {
    const next = rewriteStringValue(value, newEnvironmentId);
    return next === value ? { value, changed: false } : { value: next, changed: true };
  }
  if (Array.isArray(value)) {
    let changed = false;
    const nextArray = value.map((item) => {
      const result = rewriteStructuredValue(item, newEnvironmentId);
      if (result.changed) changed = true;
      return result.value;
    });
    return changed ? { value: nextArray, changed: true } : { value, changed: false };
  }
  if (value !== null && typeof value === "object") {
    // Only traverse plain objects; leave binary/typed values (Blob, ArrayBuffer, Date) intact.
    const proto = Object.getPrototypeOf(value) as unknown;
    if (proto !== Object.prototype && proto !== null) {
      return { value, changed: false };
    }
    const record = value as Record<string, unknown>;
    let changed = false;
    const nextObject: Record<string, unknown> = {};
    for (const [key, entryValue] of Object.entries(record)) {
      const nextKey = rewriteLegacyIdentifier(key, newEnvironmentId);
      const rewrittenValue = rewriteStructuredValue(entryValue, newEnvironmentId);
      if (nextKey !== key || rewrittenValue.changed) {
        changed = true;
      }
      // Prefer an existing entry already keyed by `newEnvironmentId` over an older migrated one.
      if (nextKey !== key && Object.hasOwn(record, nextKey)) {
        continue;
      }
      nextObject[nextKey] = rewrittenValue.value;
    }
    return changed ? { value: nextObject, changed: true } : { value, changed: false };
  }
  return { value, changed: false };
}

function rewriteJsonString(raw: string, newEnvironmentId: string): string | null {
  if (!raw.includes(LEGACY_LOCAL_ENVIRONMENT_ID)) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  const rewritten = rewriteStructuredValue(parsed, newEnvironmentId);
  if (!rewritten.changed) {
    return null;
  }
  return JSON.stringify(rewritten.value);
}

function migrateLocalStorage(storage: Storage, newEnvironmentId: string): boolean {
  let migratedAny = false;
  const keys: string[] = [];
  for (let index = 0; index < storage.length; index += 1) {
    const key = storage.key(index);
    if (key !== null && key !== LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY) {
      keys.push(key);
    }
  }

  for (const key of keys) {
    let rawValue: string | null;
    try {
      rawValue = storage.getItem(key);
    } catch {
      continue;
    }
    if (rawValue === null) {
      continue;
    }
    const nextKey = rewriteLegacyIdentifier(key, newEnvironmentId);
    const hasLegacyInKey = nextKey !== key;
    const hasLegacyInValue = rawValue.includes(LEGACY_LOCAL_ENVIRONMENT_ID);
    if (!hasLegacyInKey && !hasLegacyInValue) {
      continue;
    }

    const nextValue = hasLegacyInValue
      ? (rewriteJsonString(rawValue, newEnvironmentId) ??
        rewriteStringValue(rawValue, newEnvironmentId))
      : rawValue;

    if (!hasLegacyInKey && nextValue === rawValue) {
      continue;
    }

    try {
      if (hasLegacyInKey) {
        if (storage.getItem(nextKey) === null) {
          storage.setItem(nextKey, nextValue);
        }
        storage.removeItem(key);
      } else {
        storage.setItem(key, nextValue);
      }
      migratedAny = true;
    } catch {
      // Ignore quota or privacy-mode storage errors so boot never blocks.
    }
  }

  return migratedAny;
}

function openExistingDatabase(indexedDb: IDBFactory, name: string): Promise<IDBDatabase | null> {
  return new Promise((resolve) => {
    let request: IDBOpenDBRequest;
    try {
      request = indexedDb.open(name);
    } catch {
      resolve(null);
      return;
    }
    let abortedNewDb = false;
    request.onupgradeneeded = (event) => {
      // Abort when the database does not exist yet so we never create an empty schema.
      if (event.oldVersion === 0) {
        abortedNewDb = true;
        try {
          request.transaction?.abort();
        } catch {
          // Ignore abort errors on mock implementations.
        }
      }
    };
    request.onsuccess = () => {
      if (abortedNewDb) {
        request.result.close();
        resolve(null);
        return;
      }
      resolve(request.result);
    };
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  });
}

function migrateObjectStore(
  db: IDBDatabase,
  storeName: string,
  newEnvironmentId: string,
): Promise<boolean> {
  return new Promise((resolve) => {
    let transaction: IDBTransaction;
    try {
      transaction = db.transaction(storeName, "readwrite");
    } catch {
      resolve(false);
      return;
    }
    const store = transaction.objectStore(storeName);
    const hasInlineKeyPath = store.keyPath !== null;
    const entries: Array<{ readonly key: IDBValidKey; readonly value: unknown }> = [];
    let migrated = false;

    const cursorRequest = store.openCursor();
    cursorRequest.onsuccess = () => {
      const cursor = cursorRequest.result;
      if (cursor) {
        entries.push({ key: cursor.key, value: cursor.value });
        cursor.continue();
        return;
      }

      const existingKeys = new Set(entries.map((entry) => entry.key));
      for (const entry of entries) {
        const nextKey =
          typeof entry.key === "string"
            ? rewriteLegacyIdentifier(entry.key, newEnvironmentId)
            : entry.key;
        const keyChanged = nextKey !== entry.key;
        const rewritten = rewriteStructuredValue(entry.value, newEnvironmentId);
        if (!keyChanged && !rewritten.changed) {
          continue;
        }
        migrated = true;
        if (keyChanged) {
          if (!existingKeys.has(nextKey)) {
            if (hasInlineKeyPath) {
              store.put(rewritten.value);
            } else {
              store.put(rewritten.value, nextKey);
            }
            existingKeys.add(nextKey);
          }
          store.delete(entry.key);
        } else if (hasInlineKeyPath) {
          store.put(rewritten.value);
        } else {
          store.put(rewritten.value, entry.key);
        }
      }
    };
    cursorRequest.onerror = () => resolve(false);
    transaction.oncomplete = () => resolve(migrated);
    transaction.onabort = () => resolve(false);
    transaction.onerror = () => resolve(false);
  });
}

async function migrateIndexedDb(indexedDb: IDBFactory, newEnvironmentId: string): Promise<boolean> {
  let migratedAny = false;
  for (const name of INDEXED_DB_NAMES) {
    const db = await openExistingDatabase(indexedDb, name);
    if (db === null) {
      continue;
    }
    try {
      const storeNames = [...db.objectStoreNames];
      for (const storeName of storeNames) {
        const changed = await migrateObjectStore(db, storeName, newEnvironmentId);
        if (changed) {
          migratedAny = true;
        }
      }
    } finally {
      db.close();
    }
  }
  return migratedAny;
}

function migrateLocation(
  location: LegacyMigrationLocationLike,
  history: LegacyMigrationHistoryLike | null,
  newEnvironmentId: string,
): boolean {
  const nextHash = rewriteLegacyRouteHash(location.hash, newEnvironmentId);
  const nextPathname = rewriteLegacyRoutePath(location.pathname, newEnvironmentId);
  if (nextHash === location.hash && nextPathname === location.pathname) {
    return false;
  }
  try {
    if (history !== null) {
      history.replaceState(null, "", `${nextPathname}${location.search}${nextHash}`);
    } else if (nextHash !== location.hash) {
      location.hash = nextHash;
    }
    return true;
  } catch {
    return false;
  }
}

/**
 * Rewrites persisted UI state referencing `"kingscode-local"` to `newEnvironmentId`.
 * Storage and IndexedDB rewrites run once (guarded by `LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY`);
 * route hash/path rewrites are O(1) and idempotent on every launch.
 */
export async function migrateLegacyLocalEnvironmentId(
  newEnvironmentId: string,
  options: MigrateLegacyLocalEnvironmentOptions = {},
): Promise<LegacyLocalEnvironmentMigrationResult> {
  const trimmed = newEnvironmentId.trim();
  if (trimmed.length === 0 || trimmed === LEGACY_LOCAL_ENVIRONMENT_ID) {
    return {
      migratedStorage: false,
      migratedIndexedDb: false,
      migratedLocation: false,
      alreadyMigrated: false,
    };
  }

  const storage =
    options.storage !== undefined
      ? options.storage
      : typeof window !== "undefined"
        ? (() => {
            try {
              return window.localStorage;
            } catch {
              return null;
            }
          })()
        : null;
  const indexedDb =
    options.indexedDb !== undefined
      ? options.indexedDb
      : typeof indexedDB !== "undefined"
        ? indexedDB
        : null;
  const location =
    options.location !== undefined
      ? options.location
      : typeof window !== "undefined"
        ? window.location
        : null;
  const history =
    options.history !== undefined
      ? options.history
      : typeof window !== "undefined"
        ? window.history
        : null;

  const migratedLocation = location !== null ? migrateLocation(location, history, trimmed) : false;

  let alreadyMigrated = false;
  if (storage !== null) {
    try {
      const marker = storage.getItem(LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY);
      if (marker !== null && marker.length > 0) {
        alreadyMigrated = true;
      }
    } catch {
      // Proceed best-effort if reading the marker fails.
    }
  }

  if (alreadyMigrated) {
    return {
      migratedStorage: false,
      migratedIndexedDb: false,
      migratedLocation,
      alreadyMigrated: true,
    };
  }

  const migratedStorage = storage !== null ? migrateLocalStorage(storage, trimmed) : false;
  const migratedIndexedDb = indexedDb !== null ? await migrateIndexedDb(indexedDb, trimmed) : false;

  if (storage !== null) {
    try {
      storage.setItem(LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY, trimmed);
    } catch {
      // Ignore write failures in restricted storage contexts.
    }
  }

  return {
    migratedStorage,
    migratedIndexedDb,
    migratedLocation,
    alreadyMigrated: false,
  };
}
