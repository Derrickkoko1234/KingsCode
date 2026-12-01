import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { createTelemetryWorker } from "../src/index.mjs";

const VALID_HASH = "a".repeat(64);

function makeSampleEvent(overrides = {}) {
  return {
    event: "provider.turn.completed",
    distinct_id: VALID_HASH,
    timestamp: "2026-12-01T19:00:00.000Z",
    properties: {
      app_version: "0.1.0",
      release_channel: "stable",
      os: "macos",
      arch: "aarch64",
      provider_kind: "claude_code",
      agent_id: "claude-code",
      outcome: "completed",
      $ip: "203.0.113.10",
    },
    ...overrides,
  };
}

function createMockD1({ failBatch = false, exportRows = [] } = {}) {
  const inserted = [];
  const queries = [];

  return {
    inserted,
    queries,
    prepare(sql) {
      return {
        bind(...args) {
          return {
            sql,
            args,
            async all() {
              queries.push({ sql, args });
              return { results: exportRows };
            },
          };
        },
      };
    },
    async batch(statements) {
      if (failBatch) {
        throw new Error("D1 quota exceeded");
      }
      for (const stmt of statements) {
        inserted.push(stmt.args);
      }
      return statements.map(() => ({ success: true }));
    },
  };
}

describe("KingsCode telemetry ingest Cloudflare Worker", () => {
  it("responds to GET /health", async () => {
    const worker = createTelemetryWorker();
    const res = await worker.fetch(new Request("https://ingest.example.com/health"), {});
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), { ok: true });
  });

  it("rejects unauthorized batches when INGEST_TOKEN is set", async () => {
    const worker = createTelemetryWorker();
    const req = new Request("https://ingest.example.com/batch/", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        api_key: "wrong-token",
        batch: [makeSampleEvent()],
      }),
    });
    const res = await worker.fetch(req, { INGEST_TOKEN: "expected-token" });
    assert.equal(res.status, 401);
  });

  it("rejects payloads exceeding 64 KiB", async () => {
    const worker = createTelemetryWorker();
    const huge = "x".repeat(70 * 1024);
    const req = new Request("https://ingest.example.com/batch/", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ api_key: "tok", padding: huge, batch: [] }),
    });
    const res = await worker.fetch(req, { INGEST_TOKEN: "tok" });
    assert.equal(res.status, 413);
  });

  it("rejects unknown event names and non-SHA-256 distinct_ids", async () => {
    const worker = createTelemetryWorker();
    const req = new Request("https://ingest.example.com/batch/", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        api_key: "tok",
        batch: [
          makeSampleEvent({ event: "arbitrary.unlisted.event" }),
          makeSampleEvent({ distinct_id: "not-a-sha256-hash" }),
        ],
      }),
    });
    const res = await worker.fetch(req, { INGEST_TOKEN: "tok" });
    assert.equal(res.status, 400);
  });

  it("archives sanitized events to D1 and forwards to PostHog using server-side secret key", async () => {
    const db = createMockD1();
    const forwardedCalls = [];
    const worker = createTelemetryWorker({
      nowIso: () => "2026-12-01T19:05:00.000Z",
      fetchImpl: async (url, init) => {
        forwardedCalls.push({ url, body: JSON.parse(init.body) });
        return new Response(JSON.stringify({ status: 1 }), { status: 200 });
      },
    });

    const req = new Request("https://ingest.example.com/batch/", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        api_key: "client-ingest-token",
        batch: [makeSampleEvent()],
      }),
    });

    const res = await worker.fetch(req, {
      DB: db,
      INGEST_TOKEN: "client-ingest-token",
      POSTHOG_API_KEY: "phc_real_server_secret",
      POSTHOG_HOST: "https://eu.i.posthog.com",
    });

    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), {
      ok: true,
      accepted: 1,
      archived: true,
      forwarded: true,
    });

    // D1 row has expected metadata and stripped $ip.
    assert.equal(db.inserted.length, 1);
    const [row] = db.inserted;
    assert.equal(row[0], "2026-12-01T19:05:00.000Z");
    assert.equal(row[1], "2026-12-01T19:00:00.000Z");
    assert.equal(row[2], "provider.turn.completed");
    assert.equal(row[3], VALID_HASH);
    assert.equal(row[4], "0.1.0");
    assert.equal(row[5], "stable");
    assert.equal(row[6], "macos");
    assert.equal(row[7], "aarch64");
    const archivedProps = JSON.parse(row[8]);
    assert.equal(archivedProps.$ip, undefined);
    assert.equal(archivedProps.$process_person_profile, false);

    // PostHog forwarding replaces api_key with server secret and suppresses IP/person profiles.
    assert.equal(forwardedCalls.length, 1);
    assert.equal(forwardedCalls[0].url, "https://eu.i.posthog.com/batch/");
    assert.equal(forwardedCalls[0].body.api_key, "phc_real_server_secret");
    assert.equal(forwardedCalls[0].body.batch[0].properties.$ip, null);
    assert.equal(forwardedCalls[0].body.batch[0].properties.$process_person_profile, false);
  });

  it("stays resilient when one sink fails and returns 502 only when all configured sinks fail", async () => {
    const db = createMockD1();
    const failingPostHogWorker = createTelemetryWorker({
      fetchImpl: async () => new Response("upstream error", { status: 500 }),
    });

    const resPartial = await failingPostHogWorker.fetch(
      new Request("https://ingest.example.com/batch/", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ api_key: "tok", batch: [makeSampleEvent()] }),
      }),
      { DB: db, INGEST_TOKEN: "tok", POSTHOG_API_KEY: "phc_real" },
    );
    assert.equal(resPartial.status, 200);
    assert.deepEqual(await resPartial.json(), {
      ok: true,
      accepted: 1,
      archived: true,
      forwarded: false,
    });

    const failingDb = createMockD1({ failBatch: true });
    const resBothFailed = await failingPostHogWorker.fetch(
      new Request("https://ingest.example.com/batch/", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ api_key: "tok", batch: [makeSampleEvent()] }),
      }),
      { DB: failingDb, INGEST_TOKEN: "tok", POSTHOG_API_KEY: "phc_real" },
    );
    assert.equal(resBothFailed.status, 502);
  });

  it("exports archived events as NDJSON with Bearer auth and cursor pagination", async () => {
    const db = createMockD1({
      exportRows: [
        {
          id: 1,
          received_at: "2026-12-01T19:05:00.000Z",
          event_timestamp: "2026-12-01T19:00:00.000Z",
          event_name: "app.started",
          distinct_id: VALID_HASH,
          app_version: "0.1.0",
          release_channel: "stable",
          os: "macos",
          arch: "aarch64",
          properties_json: JSON.stringify({ project_count: 2 }),
        },
        {
          id: 2,
          received_at: "2026-12-01T19:06:00.000Z",
          event_timestamp: "2026-12-01T19:01:00.000Z",
          event_name: "feature.used",
          distinct_id: VALID_HASH,
          app_version: "0.1.0",
          release_channel: "stable",
          os: "macos",
          arch: "aarch64",
          properties_json: JSON.stringify({ feature: "git_commit" }),
        },
      ],
    });
    const worker = createTelemetryWorker();

    // Disabled when EXPORT_TOKEN is unset.
    const disabledRes = await worker.fetch(new Request("https://ingest.example.com/export"), {
      DB: db,
    });
    assert.equal(disabledRes.status, 404);

    // Rejects missing/wrong Bearer token.
    const unauthRes = await worker.fetch(
      new Request("https://ingest.example.com/export", {
        headers: { authorization: "Bearer wrong" },
      }),
      { DB: db, EXPORT_TOKEN: "secret-export-token" },
    );
    assert.equal(unauthRes.status, 401);

    // Streams NDJSON and emits X-Next-Cursor when more rows exist.
    const okRes = await worker.fetch(
      new Request("https://ingest.example.com/export?after_id=0&limit=1", {
        headers: { authorization: "Bearer secret-export-token" },
      }),
      { DB: db, EXPORT_TOKEN: "secret-export-token" },
    );
    assert.equal(okRes.status, 200);
    assert.equal(okRes.headers.get("x-next-cursor"), "1");
    const lines = (await okRes.text()).trim().split("\n");
    assert.equal(lines.length, 1);
    const parsed = JSON.parse(lines[0]);
    assert.equal(parsed.id, 1);
    assert.equal(parsed.event, "app.started");
    assert.deepEqual(parsed.properties, { project_count: 2 });
  });
});
