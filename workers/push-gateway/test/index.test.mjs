// Test the public wire contract and exercise the replay object with an in-memory SQLite database.

import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";
import { canonicalOrigin, verifyDelivery } from "../src/contract.ts";
import worker, { PushSender } from "../src/index.ts";
import { apnsPayload, liveActivityPayload, signedRequest, vector } from "./fixtures.mjs";

const now = () => vector.timestamp * 1000;
const context = { waitUntil() {} };
const liveActivityPath = "/v1/live-activity";
const liveActivityUrl = vector.origin + liveActivityPath;
const liveActivityRequest = {
  body: JSON.stringify(liveActivityPayload),
  url: liveActivityUrl,
  path: liveActivityPath,
};
const authHeaders = [
  "X-KingsCode-Public-Key",
  "X-KingsCode-Timestamp",
  "X-KingsCode-Request-Id",
  "X-KingsCode-Signature",
];

function verify(request, clock = now) {
  return verifyDelivery(request, vector.origin, "/v1/push", clock);
}

describe("push wire contract", () => {
  it("matches the documented body digest, key and signature byte-for-byte", async () => {
    const request = signedRequest();
    assert.equal(request.headers.get(authHeaders[0]), vector.publicKey);
    assert.equal(request.headers.get(authHeaders[3]), vector.signature);
    assert.deepEqual(await verify(request), {
      publicKey: vector.publicKey,
      requestId: vector.requestId,
      digest: vector.digest,
      payload: apnsPayload,
    });
  });

  it("uses the configured canonical origin regardless of Host and forwarding headers", async (t) => {
    t.mock.timers.enable({ apis: ["Date"], now: now() });
    const env = {
      GATEWAY_ORIGIN: "HTTPS://PUSH.EXAMPLE.ORG:443/",
      PUSH_SENDERS: {
        getByName: () => ({ fetch: async () => new Response(null, { status: 204 }) }),
      },
    };
    assert.equal(canonicalOrigin(env.GATEWAY_ORIGIN), vector.origin);
    assert.equal(canonicalOrigin("https://PUSH.example.org:444"), "https://push.example.org:444");
    assert.throws(() => canonicalOrigin("https://push.example.org/path"));
    assert.throws(() => canonicalOrigin("http://push.example.org"));
    const url = "https://untrusted.example.org/v1/push";
    const request = signedRequest({ url });
    request.headers.set("Host", "untrusted.example.org");
    request.headers.set("X-Forwarded-Host", "untrusted.example.org");
    assert.equal((await worker.fetch(request, env, context)).status, 204);
    const forged = signedRequest({ url, origin: "https://untrusted.example.org" });
    assert.equal((await worker.fetch(forged, env, context)).status, 401);
  });

  it("routes only HTTPS POST /v1/push with no query", async () => {
    const env = { GATEWAY_ORIGIN: vector.origin };
    const method = await worker.fetch(new Request(vector.origin + "/v1/push"), env, context);
    assert.equal(method.status, 405);
    assert.equal(method.headers.get("Allow"), "POST");
    for (const url of [
      vector.origin + "/v1/push?",
      vector.origin + "/v1/push?token=opaque",
      vector.origin + "/v1/push/",
      vector.origin + "/health",
      "http://push.example.org/v1/push",
    ]) {
      assert.equal((await worker.fetch(signedRequest({ url }), env, context)).status, 404);
    }
  });

  it("allows exactly 300 seconds of skew in either direction and rechecks after upload", async () => {
    for (const offset of [-301, -300, 300, 301]) {
      const result = await verify(signedRequest({ timestamp: vector.timestamp + offset }));
      assert.equal(result === 401, Math.abs(offset) > 300);
    }
    let time = now();
    const signed = signedRequest();
    const stream = new ReadableStream({
      start(controller) {
        controller.enqueue(Buffer.from(vector.body));
      },
      pull(controller) {
        time = now() + 301_000;
        controller.close();
      },
    });
    const request = new Request(signed.url, {
      method: "POST",
      headers: signed.headers,
      body: stream,
      duplex: "half",
    });
    assert.equal(await verify(request, () => time), 401);
  });

  it("rejects missing, repeated and malformed authentication headers", async () => {
    for (const header of authHeaders) {
      const missing = signedRequest();
      missing.headers.delete(header);
      assert.equal(await verify(missing), 401, header);
      const repeated = signedRequest();
      repeated.headers.append(header, repeated.headers.get(header));
      assert.equal(await verify(repeated), 401, header);
    }
    for (const [header, value] of [
      [authHeaders[0], vector.publicKey.slice(0, -1) + "p"], // Same bytes, noncanonical last bits.
      [authHeaders[0], vector.publicKey + "="],
      [authHeaders[1], "0" + vector.timestamp],
      [authHeaders[1], "+" + vector.timestamp],
      [authHeaders[2], "33333333-3333-3333-8333-333333333333"],
      [authHeaders[2], "AB333333-3333-4333-8333-333333333333"],
      [authHeaders[3], vector.signature + "="],
    ]) {
      const request = signedRequest();
      request.headers.set(header, value);
      assert.equal(await verify(request), 401, value);
    }
  });

  it("rejects tampered body bytes and signatures for an Ed25519 key with no secret", async () => {
    const request = signedRequest();
    const changed = new Request(request.url, {
      method: request.method,
      headers: request.headers,
      body: vector.body + "\n",
    });
    assert.equal(await verify(changed), 401);

    // Identity public key, R = base point, S = 1 satisfies the verification equation for any body.
    const key = Buffer.alloc(32);
    key[0] = 1;
    const signature = Buffer.alloc(64);
    signature.fill(0x66, 0, 32);
    signature[0] = 0x58;
    signature[32] = 1;
    request.headers.set(authHeaders[0], key.toString("base64url"));
    request.headers.set(authHeaders[3], signature.toString("base64url"));
    assert.equal(await verify(request), 401);
  });

  it("rejects malformed types, fields, encodings, links and platform tokens", async () => {
    const invalid = [
      { title: "Run failed" },
      { eventKind: "toString" },
      { eventKind: "unknown" },
      { platform: "webpush" },
      { deviceToken: "a".repeat(31) },
      { deviceToken: "a".repeat(33) },
      { deviceToken: "a".repeat(514) },
      { deviceToken: "z".repeat(32) },
      { deviceToken: null },
      { platform: "fcm", deviceToken: "x".repeat(15) },
      { platform: "fcm", deviceToken: "x".repeat(4097) },
      { platform: "fcm", deviceToken: "fcm_token/with/slash" },
      { deepLink: apnsPayload.deepLink + "?extra" },
      { deepLink: apnsPayload.deepLink + "\n" },
      {
        deepLink:
          "kingscode://thread/AAAAAAAA-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222",
      },
      { deepLink: "https://push.example.org" },
      { collapseId: "a".repeat(43) },
      { collapseId: apnsPayload.collapseId + "=" },
      { unexpected: "field" },
    ];
    for (const changes of invalid) {
      const body = JSON.stringify({ ...apnsPayload, ...changes });
      assert.equal(await verify(signedRequest({ body })), 400, JSON.stringify(changes));
    }
    for (const body of [
      vector.body.replace('"title":"Run finished"', '"other":"Run finished"'),
      '{"title":"duplicate",' + vector.body.slice(1),
      '{"\\u0074itle":null,' + vector.body.slice(1),
      Buffer.concat([Buffer.from(vector.body), Buffer.from([0xff])]),
      "\uFEFF" + vector.body,
      "{",
      " ".repeat(32 * 1024) + vector.body,
    ]) {
      assert.equal(await verify(signedRequest({ body })), 400);
    }
    const wrongContentType = signedRequest();
    wrongContentType.headers.set("Content-Type", "text/plain");
    assert.equal(await verify(wrongContentType), 400);
    const tooLong = signedRequest();
    tooLong.headers.set("Content-Length", String(32 * 1024 + 1));
    assert.equal(await verify(tooLong), 400);
  });

  it("accepts all fixed titles, escaped JSON, token limits and inbox links", async () => {
    for (const [eventKind, title] of Object.entries({
      approval_requested: "Approval needed",
      user_input_requested: "Input needed",
      secret_requested: "Secret needed",
      turn_completed: "Run finished",
      turn_failed: "Run failed",
      bot_notification: "Bot notification",
    })) {
      const payload = { ...apnsPayload, eventKind, title, deviceToken: "Ff".repeat(256) };
      assert.deepEqual(
        (await verify(signedRequest({ body: JSON.stringify(payload) }))).payload,
        payload,
      );
    }
    const payload = {
      ...apnsPayload,
      platform: "fcm",
      deviceToken: "aA-_:0".repeat(682) + "abCD",
      deepLink: "kingscode:///",
    };
    const body = JSON.stringify(payload).replace(payload.deviceToken, "\\u0061".repeat(4096));
    assert.deepEqual((await verify(signedRequest({ body }))).payload, {
      ...payload,
      deviceToken: "a".repeat(4096),
    });
  });
});

describe("Live Activity wire contract", () => {
  it("requires the exact fields, token format, integer seconds and allowed event/status pairs", async () => {
    const verifyActivity = (body) =>
      verifyDelivery(
        signedRequest({ ...liveActivityRequest, body }),
        vector.origin,
        liveActivityPath,
        now,
      );
    for (const changes of [
      { activityToken: null },
      { activityToken: "b".repeat(30) },
      { activityToken: "b".repeat(33) },
      { activityToken: "b".repeat(514) },
      { activityToken: "z".repeat(32) },
      { activityToken: "b".repeat(33) + "\n" },
      { event: "start" },
      { event: "end", status: "running" },
      { event: "end", status: "needs_action" },
      { status: "completed" },
      { status: "failed" },
      { status: "other" },
      { startedAt: 0.5 },
      { startedAt: String(liveActivityPayload.startedAt) },
      { timestamp: null },
      { timestamp: 0.5 },
      { timestamp: Number.MAX_SAFE_INTEGER + 1 },
      { event: "end", status: "completed", timestamp: Number.MAX_SAFE_INTEGER },
      { title: "Private thread title" },
      { timestamp: undefined, title: "Private thread title" },
      { timestamp: undefined },
    ]) {
      const body = JSON.stringify({ ...liveActivityPayload, ...changes });
      assert.equal(await verifyActivity(body), 400, body);
    }
    assert.equal(
      await verifyActivity('{"\\u0074imestamp":0,' + liveActivityRequest.body.slice(1)),
      400,
    );
    assert.equal(await verifyActivity(vector.body), 400);
    const android = {
      platform: "fcm",
      deviceToken: "fake_FCM-token:0123456789",
      runId: "ab".repeat(16),
      status: "completed",
      sequence: 7,
    };
    assert.deepEqual((await verifyActivity(JSON.stringify(android))).payload, android);
    for (const changes of [
      { platform: "apns" },
      { runId: "private" },
      { deviceToken: "" },
      { status: "other" },
      { sequence: -1 },
      { title: "private" },
    ]) {
      assert.equal(await verifyActivity(JSON.stringify({ ...android, ...changes })), 400);
    }

    for (const [event, status] of [
      ["update", "running"],
      ["update", "needs_action"],
      ["end", "completed"],
      ["end", "failed"],
    ]) {
      const payload = { ...liveActivityPayload, event, status, activityToken: "aB".repeat(256) };
      const body = JSON.stringify(payload).replace('"status"', '"\\u0073tatus"');
      assert.deepEqual((await verifyActivity(body)).payload, payload);
    }
  });

  it("binds the signature to the route and shares clock skew and durable replay", async (t) => {
    const send = t.mock.fn(() => Response.json({ reason: "ExpiredToken" }, { status: 410 }));
    const { deliver } = gateway(t, send);
    assert.equal((await deliver({ ...liveActivityRequest, path: "/v1/push" })).status, 401);
    assert.equal(
      (await deliver({ ...liveActivityRequest, url: vector.origin + "/v1/push" })).status,
      401,
    );
    assert.equal(
      (await deliver({ ...liveActivityRequest, url: liveActivityUrl + "?" })).status,
      404,
    );
    assert.equal(
      (await deliver({ ...liveActivityRequest, timestamp: vector.timestamp - 301 })).status,
      401,
    );
    assert.equal(send.mock.callCount(), 0);

    const response = await deliver({ ...liveActivityRequest, timestamp: vector.timestamp - 300 });
    assert.equal(response.status, 410);
    assert.equal(response.headers.get("X-KingsCode-Error"), "token_unregistered");
    assert.equal((await deliver(liveActivityRequest)).status, 410);
    assert.equal((await deliver()).status, 409);
    assert.equal(send.mock.callCount(), 1);
  });
});

function sqliteStorage(t) {
  const db = new DatabaseSync(":memory:");
  t.after(() => db.close());
  let alarm = null;
  const storage = {
    sql: {
      exec(query, ...bindings) {
        if (query.startsWith("SELECT")) {
          const results = db.prepare(query).all(...bindings);
          return { toArray: () => results, one: () => results[0] };
        }
        if (bindings.length) db.prepare(query).run(...bindings);
        else db.exec(query);
      },
    },
    transactionSync(callback) {
      db.exec("BEGIN");
      try {
        const result = callback();
        db.exec("COMMIT");
        return result;
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
    },
    async getAlarm() {
      return alarm;
    },
    async setAlarm(time) {
      alarm = time;
    },
  };
  return { db, storage, clearAlarm: () => (alarm = null) };
}

function gateway(t, send) {
  t.mock.timers.enable({ apis: ["Date"], now: now() });
  t.mock.method(globalThis, "fetch", send);
  const senders = new Map();
  const env = {
    GATEWAY_ORIGIN: vector.origin,
    APNS_HOST: "api.push.apple.com",
    APNS_TOPIC: "org.example.kingscode",
    APNS_KEY_ID: "KEYID00001",
    APNS_TEAM_ID: "TEAM000001",
    APNS_PRIVATE_KEY: generateKeyPairSync("ec", { namedCurve: "prime256v1" }).privateKey.export({
      format: "pem",
      type: "pkcs8",
    }),
    PUSH_SENDERS: {
      getByName(name) {
        if (!senders.has(name)) {
          const fixture = sqliteStorage(t);
          senders.set(name, { ...fixture, instance: new PushSender(fixture, env) });
        }
        return {
          fetch: (url, init) => senders.get(name).instance.fetch(new Request(url, init)),
        };
      },
    },
  };
  return {
    env,
    senders,
    deliver: (options) =>
      worker.fetch(
        signedRequest({ timestamp: Math.floor(Date.now() / 1000), ...options }),
        env,
        context,
      ),
  };
}

describe("sender Durable Object", () => {
  it("rejects conflicts, returns 503 during delivery, and reuses a committed outcome after restart", async (t) => {
    const started = Promise.withResolvers();
    const finish = Promise.withResolvers();
    const send = t.mock.fn(() => {
      started.resolve();
      return finish.promise;
    });
    const { deliver, env, senders } = gateway(t, send);
    const first = deliver();
    await started.promise;
    try {
      assert.equal((await deliver()).status, 503);
      assert.equal((await deliver({ body: vector.body + " " })).status, 409);
    } finally {
      finish.resolve(Response.json({ reason: "Unregistered" }, { status: 410 }));
    }
    assert.equal((await first).status, 410);
    const sender = senders.get(vector.publicKey);
    sender.instance = new PushSender(sender, env);
    t.mock.timers.tick(1000);
    const duplicate = await deliver();
    assert.equal(duplicate.status, 410);
    assert.equal(duplicate.headers.get("X-KingsCode-Error"), "token_unregistered");
    assert.equal(await duplicate.text(), "");
    assert.equal(send.mock.callCount(), 1);
    assert.deepEqual(
      { ...sender.db.prepare("SELECT * FROM replay").get() },
      {
        request_id: vector.requestId,
        digest: vector.digest,
        expires_at: now() + 601_000,
        outcome: 410,
      },
    );
  });

  it("retries transient outcomes with the same digest, including after object restart", async (t) => {
    const send = t.mock.fn(
      () => new Response(null, { status: send.mock.callCount() === 0 ? 503 : 200 }),
    );
    t.mock.method(console, "warn", () => {});
    const { deliver, senders, env } = gateway(t, send);
    assert.equal((await deliver()).status, 503);
    const sender = senders.get(vector.publicKey);
    sender.instance = new PushSender(sender, env);
    assert.equal((await deliver({ body: vector.body + "\n" })).status, 409);
    assert.equal((await deliver()).status, 204);
    assert.equal((await deliver()).status, 204);
    assert.equal(send.mock.callCount(), 2);
  });

  it("keeps records for ten minutes after the last accepted signature and expires them by alarm", async (t) => {
    const { deliver, senders } = gateway(t, () => new Response());
    assert.equal((await deliver()).status, 204);
    const sender = senders.get(vector.publicKey);
    assert.equal(await sender.storage.getAlarm(), now() + 600_000);
    t.mock.timers.tick(590_000);
    assert.equal((await deliver({ timestamp: vector.timestamp })).status, 401);
    assert.equal((await deliver()).status, 204);
    t.mock.timers.tick(10_000);
    sender.clearAlarm();
    await sender.instance.alarm();
    assert.equal(await sender.storage.getAlarm(), now() + 1_190_000);
    assert.equal((await deliver({ body: vector.body + " " })).status, 409);
    t.mock.timers.tick(590_000);
    sender.clearAlarm();
    await sender.instance.alarm();
    assert.equal(sender.db.prepare("SELECT count(*) AS count FROM replay").get().count, 0);
    assert.equal(sender.db.prepare("SELECT count(*) AS count FROM rate_limit").get().count, 0);
    assert.equal(await sender.storage.getAlarm(), null);
    assert.equal((await deliver({ body: vector.body + " " })).status, 204);
  });

  it("rate-limits concurrent forwards across Worker calls and refills independently by public key", async (t) => {
    const send = t.mock.fn(() => new Response());
    const { deliver, senders, env } = gateway(t, send);
    const statuses = (
      await Promise.all(
        Array.from({ length: 61 }, (_, index) =>
          deliver(
            index === 0
              ? {}
              : { ...(index % 2 === 0 ? liveActivityRequest : {}), requestId: randomUUID() },
          ),
        ),
      )
    ).map((response) => response.status);
    assert.equal(statuses.filter((status) => status === 204).length, 60);
    assert.equal(statuses.filter((status) => status === 429).length, 1);
    const sender = senders.get(vector.publicKey);
    sender.instance = new PushSender(sender, env);
    assert.equal((await deliver({ requestId: randomUUID() })).status, 429);
    assert.equal((await deliver({ seed: "01".repeat(32) })).status, 204);
    t.mock.timers.tick(1000);
    assert.equal((await deliver({ requestId: randomUUID() })).status, 204);
    assert.equal(send.mock.callCount(), 62);
  });
});
