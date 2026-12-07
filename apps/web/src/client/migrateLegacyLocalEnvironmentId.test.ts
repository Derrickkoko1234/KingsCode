import { describe, expect, it, vi } from "vite-plus/test";

import {
  LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY,
  migrateLegacyLocalEnvironmentId,
  rewriteLegacyIdentifier,
  rewriteLegacyNotificationClickPayload,
  rewriteLegacyRouteHash,
} from "./migrateLegacyLocalEnvironmentId";

const REAL_ENV_ID = "8f4b0c9a-3e2d-4c1b-9a8f-1234567890ab";

function createMemoryStorage(initial: Record<string, string> = {}): Storage {
  const entries = new Map<string, string>(Object.entries(initial));
  return {
    get length() {
      return entries.size;
    },
    clear: () => {
      entries.clear();
    },
    getItem: (key: string) => entries.get(key) ?? null,
    key: (index: number) => [...entries.keys()][index] ?? null,
    removeItem: (key: string) => {
      entries.delete(key);
    },
    setItem: (key: string, value: string) => {
      entries.set(key, String(value));
    },
  };
}

class FakeIDBFactory {
  readonly databases = new Map<string, Map<string, Map<IDBValidKey, unknown>>>();

  seed(dbName: string, storeName: string, entries: ReadonlyArray<readonly [IDBValidKey, unknown]>) {
    let db = this.databases.get(dbName);
    if (!db) {
      db = new Map();
      this.databases.set(dbName, db);
    }
    let store = db.get(storeName);
    if (!store) {
      store = new Map();
      db.set(storeName, store);
    }
    for (const [key, value] of entries) {
      store.set(key, value);
    }
  }

  open(name: string): IDBOpenDBRequest {
    const request = {
      result: null as unknown as IDBDatabase,
      error: null as DOMException | null,
      transaction: null as IDBTransaction | null,
      onupgradeneeded: null as ((event: IDBVersionChangeEvent) => void) | null,
      onsuccess: null as ((event: Event) => void) | null,
      onerror: null as ((event: Event) => void) | null,
      onblocked: null as ((event: Event) => void) | null,
    };

    queueMicrotask(() => {
      const dbStores = this.databases.get(name);
      if (!dbStores) {
        let aborted = false;
        request.transaction = {
          abort: () => {
            aborted = true;
          },
        } as unknown as IDBTransaction;
        request.onupgradeneeded?.({ oldVersion: 0 } as unknown as IDBVersionChangeEvent);
        if (aborted) {
          request.error = new DOMException("Aborted", "AbortError");
          request.onerror?.(new Event("error"));
          return;
        }
      }

      const stores = dbStores ?? new Map<string, Map<IDBValidKey, unknown>>();
      const db = {
        objectStoreNames: [...stores.keys()],
        close: () => undefined,
        transaction: (storeName: string) => {
          const storeMap = stores.get(storeName);
          if (!storeMap) {
            throw new Error(`Missing store ${storeName}`);
          }
          const tx = {
            oncomplete: null as ((event: Event) => void) | null,
            onabort: null as ((event: Event) => void) | null,
            onerror: null as ((event: Event) => void) | null,
            objectStore: () => ({
              keyPath: null,
              openCursor: () => {
                const cursorReq = {
                  result: null as unknown,
                  onsuccess: null as ((event: Event) => void) | null,
                  onerror: null as ((event: Event) => void) | null,
                };
                const snapshot = [...storeMap.entries()];
                let idx = 0;
                const step = () => {
                  queueMicrotask(() => {
                    if (idx < snapshot.length) {
                      const [key, value] = snapshot[idx]!;
                      idx += 1;
                      cursorReq.result = { key, value, continue: step };
                      cursorReq.onsuccess?.(new Event("success"));
                    } else {
                      cursorReq.result = null;
                      cursorReq.onsuccess?.(new Event("success"));
                      queueMicrotask(() => {
                        tx.oncomplete?.(new Event("complete"));
                      });
                    }
                  });
                };
                step();
                return cursorReq;
              },
              put: (value: unknown, key: IDBValidKey) => {
                storeMap.set(key, value);
              },
              delete: (key: IDBValidKey) => {
                storeMap.delete(key);
              },
            }),
          };
          return tx as unknown as IDBTransaction;
        },
      };
      request.result = db as unknown as IDBDatabase;
      request.onsuccess?.(new Event("success"));
    });

    return request as unknown as IDBOpenDBRequest;
  }
}

describe("migrateLegacyLocalEnvironmentId", () => {
  it("rewrites localStorage drafts, layout state, catalog, and environment-keyed entries while preserving prose", async () => {
    const storage = createMemoryStorage({
      "t3code:composer-drafts:v1": JSON.stringify({
        state: {
          draftsByThreadKey: {
            "kingscode-local:thread-1": {
              prompt: "Please investigate kingscode-local behavior in the prompt",
              environmentId: "kingscode-local",
            },
          },
          projectDraftThreadIdByProjectKey: {
            "kingscode-local:proj-1": "draft-1",
          },
        },
      }),
      "t3code:ui-state:v1": JSON.stringify({
        projectExpandedById: { "kingscode-local:proj-1": true },
        projectOrder: ["kingscode-local:proj-1"],
        sidebarProjectScopeKeys: ["kingscode-local:proj-1"],
        threadLastVisitedAtById: { "kingscode-local:thread-1": "2026-01-01T00:00:00Z" },
      }),
      "t3code:right-panel-state:v2": JSON.stringify({
        state: {
          byThreadKey: {
            "kingscode-local:thread-1": { open: true },
          },
        },
      }),
      "kingscode:connection-catalog:v1": JSON.stringify({
        version: 1,
        selectedEnvironmentId: "kingscode-local",
        entries: [{ environmentId: "kingscode-local", label: "KingsCode Local" }],
      }),
      "t3code:github-routing:kingscode-local": JSON.stringify({
        environmentId: "kingscode-local",
        allowed: true,
      }),
      "t3code:default-theme-applied:v2:kingscode-local": "dark@2026-01-01",
    });

    const location = {
      hash: "#/kingscode-local/thread-1",
      pathname: "/",
      search: "",
    };
    const replaceState = vi.fn((_data: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const hashIdx = url.indexOf("#");
        location.hash = hashIdx === -1 ? "" : url.slice(hashIdx);
      }
    });

    const fakeIdb = new FakeIDBFactory();
    fakeIdb.seed("t3code:connection-runtime", "catalog", [
      [
        "document",
        JSON.stringify({
          entries: [{ environmentId: "kingscode-local" }],
        }),
      ],
    ]);
    fakeIdb.seed("t3code:connection-runtime", "shell", [
      [
        "kingscode-local",
        JSON.stringify({
          schemaVersion: 1,
          environmentId: "kingscode-local",
          snapshot: { projects: [] },
        }),
      ],
    ]);
    fakeIdb.seed("t3code:connection-runtime", "thread", [
      [
        "kingscode-local:thread-1",
        JSON.stringify({
          schemaVersion: 1,
          environmentId: "kingscode-local",
          threadId: "thread-1",
        }),
      ],
    ]);
    fakeIdb.seed("t3code:connection-runtime", "query", [
      [
        "kingscode-local:v1:prs",
        {
          environmentId: "kingscode-local",
          payload: "[]",
          updatedAt: 100,
          bytes: 2,
        },
      ],
    ]);
    fakeIdb.seed("t3code:browser-history:v1", "history", [
      [
        "t3code:browser-history:v1",
        {
          byProjectKey: { "kingscode-local:proj-1": [{ url: "http://localhost:3000" }] },
          projectKeyByThreadKey: { "kingscode-local:thread-1": "kingscode-local:proj-1" },
        },
      ],
    ]);

    const first = await migrateLegacyLocalEnvironmentId(REAL_ENV_ID, {
      storage,
      indexedDb: fakeIdb as unknown as IDBFactory,
      location,
      history: { replaceState },
    });

    expect(first).toEqual({
      migratedStorage: true,
      migratedIndexedDb: true,
      migratedLocation: true,
      alreadyMigrated: false,
    });

    // Draft keys & environmentId rewritten, free-form prompt text preserved intact.
    const drafts = JSON.parse(storage.getItem("t3code:composer-drafts:v1")!);
    expect(drafts.state.draftsByThreadKey[`${REAL_ENV_ID}:thread-1`]).toEqual({
      prompt: "Please investigate kingscode-local behavior in the prompt",
      environmentId: REAL_ENV_ID,
    });
    expect(drafts.state.draftsByThreadKey["kingscode-local:thread-1"]).toBeUndefined();
    expect(drafts.state.projectDraftThreadIdByProjectKey[`${REAL_ENV_ID}:proj-1`]).toBe("draft-1");

    // Layout & UI state rewritten.
    const uiState = JSON.parse(storage.getItem("t3code:ui-state:v1")!);
    expect(uiState.projectExpandedById[`${REAL_ENV_ID}:proj-1`]).toBe(true);
    expect(uiState.projectOrder).toEqual([`${REAL_ENV_ID}:proj-1`]);
    expect(uiState.sidebarProjectScopeKeys).toEqual([`${REAL_ENV_ID}:proj-1`]);
    expect(uiState.threadLastVisitedAtById[`${REAL_ENV_ID}:thread-1`]).toBe("2026-01-01T00:00:00Z");

    // Right panel & connection catalog rewritten.
    const rightPanel = JSON.parse(storage.getItem("t3code:right-panel-state:v2")!);
    expect(rightPanel.state.byThreadKey[`${REAL_ENV_ID}:thread-1`]).toEqual({ open: true });
    const catalog = JSON.parse(storage.getItem("kingscode:connection-catalog:v1")!);
    expect(catalog.selectedEnvironmentId).toBe(REAL_ENV_ID);
    expect(catalog.entries[0].environmentId).toBe(REAL_ENV_ID);

    // Key-renamed entries moved cleanly and old keys deleted.
    expect(storage.getItem("t3code:github-routing:kingscode-local")).toBeNull();
    expect(JSON.parse(storage.getItem(`t3code:github-routing:${REAL_ENV_ID}`)!)).toEqual({
      environmentId: REAL_ENV_ID,
      allowed: true,
    });
    expect(storage.getItem("t3code:default-theme-applied:v2:kingscode-local")).toBeNull();
    expect(storage.getItem(`t3code:default-theme-applied:v2:${REAL_ENV_ID}`)).toBe(
      "dark@2026-01-01",
    );

    // Route hash rewritten.
    expect(location.hash).toBe(`#/${REAL_ENV_ID}/thread-1`);

    // IndexedDB stores rewritten and nonexistent DBs not created.
    const runtimeDb = fakeIdb.databases.get("t3code:connection-runtime")!;
    expect(JSON.parse(runtimeDb.get("catalog")!.get("document") as string)).toEqual({
      entries: [{ environmentId: REAL_ENV_ID }],
    });
    expect(runtimeDb.get("shell")!.has("kingscode-local")).toBe(false);
    expect(JSON.parse(runtimeDb.get("shell")!.get(REAL_ENV_ID) as string).environmentId).toBe(
      REAL_ENV_ID,
    );
    expect(runtimeDb.get("thread")!.has("kingscode-local:thread-1")).toBe(false);
    expect(
      JSON.parse(runtimeDb.get("thread")!.get(`${REAL_ENV_ID}:thread-1`) as string).environmentId,
    ).toBe(REAL_ENV_ID);
    expect(runtimeDb.get("query")!.get(`${REAL_ENV_ID}:v1:prs`)).toEqual({
      environmentId: REAL_ENV_ID,
      payload: "[]",
      updatedAt: 100,
      bytes: 2,
    });
    const historyRecord = fakeIdb.databases
      .get("t3code:browser-history:v1")!
      .get("history")!
      .get("t3code:browser-history:v1") as {
      byProjectKey: Record<string, unknown>;
      projectKeyByThreadKey: Record<string, string>;
    };
    expect(historyRecord.byProjectKey[`${REAL_ENV_ID}:proj-1`]).toEqual([
      { url: "http://localhost:3000" },
    ]);
    expect(historyRecord.projectKeyByThreadKey[`${REAL_ENV_ID}:thread-1`]).toBe(
      `${REAL_ENV_ID}:proj-1`,
    );
    expect(fakeIdb.databases.has("t3code:project-favicons")).toBe(false);

    // Marker recorded; second run is an idempotent no-op for storage & IndexedDB.
    expect(storage.getItem(LEGACY_LOCAL_ENVIRONMENT_MIGRATION_KEY)).toBe(REAL_ENV_ID);
    const second = await migrateLegacyLocalEnvironmentId(REAL_ENV_ID, {
      storage,
      indexedDb: fakeIdb as unknown as IDBFactory,
      location,
      history: { replaceState },
    });
    expect(second).toEqual({
      migratedStorage: false,
      migratedIndexedDb: false,
      migratedLocation: false,
      alreadyMigrated: true,
    });

    // Even after storage is migrated, a stale bookmarked route hash is still rewritten.
    location.hash = "#/kingscode-local/thread-99";
    const third = await migrateLegacyLocalEnvironmentId(REAL_ENV_ID, {
      storage,
      indexedDb: fakeIdb as unknown as IDBFactory,
      location,
      history: { replaceState },
    });
    expect(third).toEqual({
      migratedStorage: false,
      migratedIndexedDb: false,
      migratedLocation: true,
      alreadyMigrated: true,
    });
    expect(location.hash).toBe(`#/${REAL_ENV_ID}/thread-99`);
  });

  it("rewrites notification payloads and route hashes cleanly", () => {
    expect(
      rewriteLegacyNotificationClickPayload(
        {
          threadId: "thread-1",
          environmentId: "kingscode-local",
          tag: "kingscode-local:thread-1",
        },
        REAL_ENV_ID,
      ),
    ).toEqual({
      threadId: "thread-1",
      environmentId: REAL_ENV_ID,
      tag: `${REAL_ENV_ID}:thread-1`,
    });

    expect(
      rewriteLegacyNotificationClickPayload(
        {
          threadId: "thread-2",
          environmentId: "other-env",
          tag: "other-env:thread-2",
        },
        REAL_ENV_ID,
      ),
    ).toEqual({
      threadId: "thread-2",
      environmentId: "other-env",
      tag: "other-env:thread-2",
    });

    expect(rewriteLegacyRouteHash("#/linked/kingscode-local/env-b/thread-1", REAL_ENV_ID)).toBe(
      `#/linked/${REAL_ENV_ID}/env-b/thread-1`,
    );
    expect(rewriteLegacyIdentifier("note about kingscode-local", REAL_ENV_ID)).toBe(
      "note about kingscode-local",
    );
  });
});
