// Check the upstream wire requests, signed credentials, and sanitized error handling using mock fetch.

import assert from "node:assert/strict";
import { generateKeyPairSync, verify } from "node:crypto";
import { it } from "node:test";
import { createProviderSender } from "../src/providers.ts";
import { apnsPayload, liveActivityPayload, vector } from "./fixtures.mjs";

const APPLE = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
const GOOGLE = generateKeyPairSync("rsa", { modulusLength: 2048 });
const email = "push@example-project.iam.gserviceaccount.com";
const OAUTH_URL = "https://oauth2.googleapis.com/token";
const FCM_ERROR = "type.googleapis.com/google.firebase.fcm.v1.FcmError";
const BAD_REQUEST = "type.googleapis.com/google.rpc.BadRequest";
const fcmPayload = { ...apnsPayload, platform: "fcm", deviceToken: "fake_FCM-token:0123456789" };
const env = {
  APNS_PRIVATE_KEY: APPLE.privateKey.export({ type: "pkcs8", format: "pem" }),
  APNS_KEY_ID: "KEYID00001",
  APNS_TEAM_ID: "TEAM000001",
  APNS_TOPIC: "org.example.kingscode",
  APNS_HOST: "api.push.apple.com",
  FCM_PROJECT_ID: "example-project",
  FCM_SERVICE_ACCOUNT_JSON: JSON.stringify({
    client_email: email,
    private_key: GOOGLE.privateKey.export({ type: "pkcs8", format: "pem" }),
    private_key_id: "firebase-key-id",
    token_uri: "https://ignored.invalid/token",
  }),
};

function decodeJwt(jwt, key) {
  const [header, payload, signature] = jwt.split(".");
  assert.ok(
    verify("sha256", Buffer.from(`${header}.${payload}`), key, Buffer.from(signature, "base64url")),
  );
  return [header, payload].map((part) => JSON.parse(Buffer.from(part, "base64url")));
}

function oauthResponse(token = "test-oauth-access-token") {
  return Response.json({ access_token: token, expires_in: 3600 });
}

it("sends a title-only APNs alert using one ES256 JWT until refresh", async () => {
  let time = vector.timestamp * 1000;
  const tokens = [];
  const sendPush = createProviderSender(
    { ...env, APNS_HOST: "api.sandbox.push.apple.com" },
    async (url, init) => {
      assert.equal(url, `https://api.sandbox.push.apple.com/3/device/${apnsPayload.deviceToken}`);
      assert.equal(init.method, "POST");
      assert.equal(init.redirect, "manual");
      assert.equal(init.headers.get("apns-topic"), env.APNS_TOPIC);
      assert.equal(init.headers.get("apns-push-type"), "alert");
      assert.equal(init.headers.get("apns-collapse-id"), apnsPayload.collapseId);
      assert.equal(Buffer.byteLength(init.headers.get("apns-collapse-id")), 43);
      assert.deepEqual(JSON.parse(init.body), {
        aps: { alert: { title: apnsPayload.title } },
        deepLink: apnsPayload.deepLink,
      });
      tokens.push(init.headers.get("authorization").slice("bearer ".length));
      return new Response(null, { status: 200 });
    },
    () => time,
  );
  assert.deepEqual(await Promise.all([sendPush(apnsPayload), sendPush(apnsPayload)]), [204, 204]);
  assert.equal(tokens[0], tokens[1]);
  assert.deepEqual(decodeJwt(tokens[0], { key: APPLE.publicKey, dsaEncoding: "ieee-p1363" }), [
    { alg: "ES256", kid: env.APNS_KEY_ID, typ: "JWT" },
    { iss: env.APNS_TEAM_ID, iat: vector.timestamp },
  ]);
  time += 50 * 60_000 - 1;
  assert.equal(await sendPush(apnsPayload), 204);
  assert.equal(tokens[0], tokens[2]);
  time++;
  assert.equal(await sendPush(apnsPayload), 204);
  assert.notEqual(tokens[0], tokens[3]);
  assert.equal(
    decodeJwt(tokens[3], { key: APPLE.publicKey, dsaEncoding: "ieee-p1363" })[1].iat,
    vector.timestamp + 50 * 60,
  );
});

it("sends exact APNs Live Activity headers and state with the alert sender's cached JWT", async (t) => {
  const fetchProvider = t.mock.fn(async () => new Response());
  const sendPush = createProviderSender(env, fetchProvider, () => vector.timestamp * 1000);
  assert.equal(await sendPush(apnsPayload), 204);
  const alertAuthorization = fetchProvider.mock.calls[0].arguments[1].headers.get("authorization");
  const { startedAt, timestamp, activityToken } = liveActivityPayload;

  for (const [event, status, priority, extra] of [
    ["update", "running", "5", {}],
    [
      "update",
      "needs_action",
      "10",
      { alert: { title: "Input needed", body: "A run needs your action" } },
    ],
    ["end", "completed", "10", { "dismissal-date": timestamp + 900 }],
    ["end", "failed", "10", { "dismissal-date": timestamp + 900 }],
  ]) {
    assert.equal(await sendPush({ ...liveActivityPayload, event, status }), 204);
    const [url, init] = fetchProvider.mock.calls.at(-1).arguments;
    assert.equal(url, `https://api.push.apple.com/3/device/${activityToken}`);
    assert.equal(init.method, "POST");
    assert.equal(init.redirect, "manual");
    assert.deepEqual(Object.fromEntries(init.headers), {
      "apns-priority": priority,
      "apns-push-type": "liveactivity",
      "apns-topic": "org.example.kingscode.push-type.liveactivity",
      authorization: alertAuthorization,
      "content-type": "application/json",
    });
    assert.deepEqual(JSON.parse(init.body), {
      aps: {
        timestamp,
        event,
        "content-state": {
          name: "AgentRun",
          props: `{"status":"${status}","startedAt":${startedAt}}`,
        },
        ...extra,
      },
    });
  }
  assert.equal(fetchProvider.mock.callCount(), 5);
});

it("exchanges an RS256 JWT for OAuth credentials and reuses the token across FCM sends", async () => {
  let time = vector.timestamp * 1000;
  let grants = 0;
  const sendPush = createProviderSender(
    env,
    async (url, init) => {
      assert.equal(init.method, "POST");
      assert.equal(init.redirect, "manual");
      if (url === OAUTH_URL) {
        grants++;
        assert.equal(init.body.get("grant_type"), "urn:ietf:params:oauth:grant-type:jwt-bearer");
        const iat = Math.floor(time / 1000);
        assert.deepEqual(decodeJwt(init.body.get("assertion"), GOOGLE.publicKey), [
          { alg: "RS256", kid: "firebase-key-id", typ: "JWT" },
          {
            iss: email,
            scope: "https://www.googleapis.com/auth/firebase.messaging",
            aud: OAUTH_URL,
            iat,
            exp: iat + 3600,
          },
        ]);
        return oauthResponse(`test-token-${grants}`);
      }
      assert.equal(url, "https://fcm.googleapis.com/v1/projects/example-project/messages:send");
      assert.deepEqual(JSON.parse(init.body), {
        message: {
          token: fcmPayload.deviceToken,
          notification: { title: fcmPayload.title },
          data: { deepLink: fcmPayload.deepLink },
          android: { collapse_key: fcmPayload.collapseId },
          apns: { headers: { "apns-collapse-id": fcmPayload.collapseId } },
        },
      });
      assert.equal(init.headers.get("authorization"), `Bearer test-token-${grants}`);
      return Response.json({ name: "projects/example-project/messages/fake" });
    },
    () => time,
  );
  assert.equal(await sendPush(fcmPayload), 204);
  time += 3_569_999;
  assert.equal(await sendPush(fcmPayload), 204);
  assert.equal(grants, 1);
  time++;
  assert.equal(await sendPush(fcmPayload), 204);
  assert.equal(grants, 2);
});

it("maps only definitive Apple token failures to 410 and treats provider auth and throttling as transient", async (t) => {
  t.mock.method(console, "warn", () => {});
  let response;
  const sendPush = createProviderSender(env, async () => response);
  for (const [status, reason, expected] of [
    [200, null, 204],
    [410, null, 410],
    [410, "Unregistered", 410],
    [410, "ExpiredToken", 410],
    [400, "BadDeviceToken", 400],
    [400, "BadCollapseId", 400],
    [413, "PayloadTooLarge", 400],
    [400, "DeviceTokenNotForTopic", 503],
    [400, "BadTopic", 503],
    [403, "InvalidProviderToken", 503],
    [403, "BadEnvironmentKeyIdInToken", 503],
    [429, "TooManyRequests", 503],
    [429, "TooManyProviderTokenUpdates", 503],
    [500, "InternalServerError", 503],
    [503, "Shutdown", 503],
  ]) {
    response = reason ? Response.json({ reason }, { status }) : new Response(null, { status });
    assert.equal(await sendPush(apnsPayload), expected, `${status} ${reason}`);
  }
});

it("discerns FCM registration failures from ambiguous 404s, payload errors and configuration failures", async (t) => {
  t.mock.method(console, "warn", () => {});
  let response;
  const sendPush = createProviderSender(env, async (url) =>
    url === OAUTH_URL ? oauthResponse() : response,
  );
  const errorCode = (errorCode) => ({ "@type": FCM_ERROR, errorCode });
  const fields = (...names) => ({
    "@type": BAD_REQUEST,
    fieldViolations: names.map((field) => ({ field })),
  });
  for (const [status, code, details, message, expected] of [
    [404, "NOT_FOUND", [errorCode("UNREGISTERED")], "", 410],
    [404, "NOT_FOUND", [fields("message.token")], "", 410],
    [404, "NOT_FOUND", [], "Requested entity was not found.", 503],
    [404, "NOT_FOUND", [errorCode("SENDER_ID_MISMATCH")], "", 503],
    [404, "NOT_FOUND", [errorCode("SENDER_ID_MISMATCH"), fields("message.token")], "", 503],
    [400, "INVALID_ARGUMENT", [fields("message.token")], "", 410],
    [
      400,
      "INVALID_ARGUMENT",
      [errorCode("INVALID_ARGUMENT")],
      "The registration token is not a valid FCM registration token",
      410,
    ],
    [400, "INVALID_ARGUMENT", [errorCode("INVALID_ARGUMENT")], "Unknown invalid argument", 503],
    [400, "INVALID_ARGUMENT", [fields("message.data[0].value")], "", 400],
    [400, "INVALID_ARGUMENT", [fields("message.token", "message.data[0].value")], "", 400],
    [401, "UNAUTHENTICATED", [errorCode("THIRD_PARTY_AUTH_ERROR")], "", 503],
    [403, "PERMISSION_DENIED", [errorCode("SENDER_ID_MISMATCH")], "", 503],
    [302, "", [], "", 503],
    [429, "QUOTA_EXCEEDED", [], "", 503],
    [500, "INTERNAL", [], "", 503],
    [503, "UNAVAILABLE", [], "", 503],
  ]) {
    response = Response.json({ error: { status: code, details, message } }, { status });
    assert.equal(
      await sendPush(fcmPayload),
      expected,
      `${status} ${code} ${JSON.stringify(details)}`,
    );
  }
});

it("redacts provider errors, thrown network diagnostics, malformed secrets, and OAuth failures", async (t) => {
  const warn = t.mock.method(console, "warn", () => {});
  const privateData = [
    apnsPayload.deviceToken,
    apnsPayload.deepLink,
    vector.body,
    vector.signature,
  ].join(" ");
  const rejected = createProviderSender(env, async () =>
    Response.json({ reason: privateData }, { status: 403 }),
  );
  assert.equal(await rejected(apnsPayload), 503);
  const offline = createProviderSender(env, async () => {
    throw new Error(privateData);
  });
  assert.equal(await offline(apnsPayload), 503);
  assert.equal(await offline(fcmPayload), 503);
  const invalidSecret = createProviderSender(
    { ...env, FCM_SERVICE_ACCOUNT_JSON: privateData },
    () => {
      assert.fail("invalid credentials must fail before fetch");
    },
  );
  assert.equal(await invalidSecret(fcmPayload), 503);
  const invalidGrant = createProviderSender(env, async (url) => {
    assert.equal(url, OAUTH_URL);
    return Response.json({ error: privateData }, { status: 401 });
  });
  assert.equal(await invalidGrant(fcmPayload), 503);
  assert.deepEqual(
    warn.mock.calls.map(({ arguments: args }) => args),
    [
      ["push_gateway_provider_rejected", "apns", 403],
      ["push_gateway_provider_unreachable", "apns"],
      ["push_gateway_credentials_failed", "fcm"],
      ["push_gateway_credentials_failed", "fcm"],
      ["push_gateway_credentials_failed", "fcm"],
    ],
  );
});

it("routes Android run updates as ordered data without a second alert", async () => {
  const runId = "ab".repeat(16);
  const deviceToken = fcmPayload.deviceToken;
  for (const status of ["running", "needs_action", "completed", "failed"]) {
    let body;
    const send = createProviderSender(env, async (url, init) => {
      if (url === OAUTH_URL) return oauthResponse();
      body = JSON.parse(init.body);
      return new Response();
    });
    assert.equal(await send({ platform: "fcm", runId, deviceToken, status, sequence: 7 }), 204);
    assert.deepEqual(body, {
      message: {
        token: deviceToken,
        data: { agentRunId: runId, status, sequence: "7" },
        android: {
          collapse_key: runId,
          priority: status === "running" ? "normal" : "high",
          ttl: "900s",
        },
      },
    });
  }
});
