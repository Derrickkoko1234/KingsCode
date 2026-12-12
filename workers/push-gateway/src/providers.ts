// Mint provider credentials, forward minimal alerts, and translate upstream responses.

import { base64Url, type DeliveryPayload, LIVE_ACTIVITY_DISMISSAL_SECONDS } from "./contract.ts";

const GOOGLE_TOKEN_URL = "https://oauth2.googleapis.com/token";
const FCM_SCOPE = "https://www.googleapis.com/auth/firebase.messaging";
const FCM_ERROR = "type.googleapis.com/google.firebase.fcm.v1.FcmError";
const BAD_REQUEST = "type.googleapis.com/google.rpc.BadRequest";
const APNS_REFRESH_MS = 50 * 60 * 1000;
const PROVIDER_TIMEOUT_MS = 4000; // Leave room for the daemon's five-second HTTP timeout.
const encoder = new TextEncoder();

/** Provider configuration and secrets supplied by Wrangler. */
export interface ProviderEnv {
  APNS_PRIVATE_KEY: string;
  APNS_KEY_ID: string;
  APNS_TEAM_ID: string;
  APNS_TOPIC: string;
  APNS_HOST: string;
  FCM_PROJECT_ID: string;
  FCM_SERVICE_ACCOUNT_JSON: string;
}

/** A provider's terminal result or a retryable failure. */
export type ProviderOutcome = 204 | 400 | 410 | 503;

function pkcs8(pem: string): Uint8Array {
  const match = /^-----BEGIN PRIVATE KEY-----\s+([A-Za-z0-9+/=\s]+)-----END PRIVATE KEY-----$/.exec(
    pem.trim(),
  );
  if (!match) throw new Error("Expected a PKCS#8 private key");
  return Uint8Array.from(atob(match[1].replace(/\s/g, "")), (char) => char.charCodeAt(0));
}

async function signJwt(
  pem: string,
  algorithm: "ES256" | "RS256",
  kid: string,
  claims: Record<string, string | number>,
): Promise<string> {
  const key = await crypto.subtle.importKey(
    "pkcs8",
    pkcs8(pem),
    algorithm === "ES256"
      ? { name: "ECDSA", namedCurve: "P-256" }
      : { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const header = base64Url(encoder.encode(JSON.stringify({ alg: algorithm, kid, typ: "JWT" })));
  const payload = base64Url(encoder.encode(JSON.stringify(claims)));
  const input = `${header}.${payload}`;
  // WebCrypto returns the raw P-256 r || s encoding required by JWT.
  const signature = await crypto.subtle.sign(
    algorithm === "ES256" ? { name: "ECDSA", hash: "SHA-256" } : "RSASSA-PKCS1-v1_5",
    key,
    encoder.encode(input),
  );
  return `${input}.${base64Url(new Uint8Array(signature))}`;
}

function object(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" ? (value as Record<string, unknown>) : {};
}

async function responseJson(response: Response): Promise<Record<string, unknown>> {
  try {
    return object(await response.json());
  } catch {
    return {};
  }
}

function discardBody(response: Response): void {
  void response.body?.cancel().catch(() => undefined);
}

async function apnsOutcome(response: Response): Promise<ProviderOutcome> {
  const { status } = response;
  if (status === 400 || status === 410) {
    const { reason } = await responseJson(response);
    if (reason === "Unregistered" || reason === "ExpiredToken") return 410;
    if (status === 410 && reason === undefined) return 410;
    // Apple also sends BadDeviceToken for valid tokens when APNS_HOST is the wrong environment
    // (sandbox vs production). Treating it as unregistered would let one gateway misconfiguration
    // delete every iOS registration, so keep the token; the app replaces bad tokens on launch.
    if (
      reason === "BadDeviceToken" ||
      reason === "BadCollapseId" ||
      reason === "PayloadEmpty" ||
      reason === "PayloadTooLarge"
    ) {
      return 400;
    }
    // BadTopic, DeviceTokenNotForTopic, and other configuration errors retain registrations.
    return 503;
  }
  discardBody(response);
  return response.ok ? 204 : status === 413 ? 400 : 503;
}

async function fcmOutcome(response: Response): Promise<ProviderOutcome> {
  const { status } = response;
  if (status !== 400 && status !== 404) {
    discardBody(response);
    return response.ok ? 204 : status === 413 ? 400 : 503;
  }
  const error = object((await responseJson(response)).error);
  const details = Array.isArray(error.details) ? error.details.map(object) : [];
  const fcmCode = details.find((detail) => detail["@type"] === FCM_ERROR)?.errorCode;
  const badRequest = details.find((detail) => detail["@type"] === BAD_REQUEST);
  const fields = Array.isArray(badRequest?.fieldViolations)
    ? badRequest.fieldViolations.map((violation: unknown) => object(violation).field)
    : [];
  const tokenFieldOnly = fields.length > 0 && fields.every((field) => field === "message.token");
  const invalidTokenMessage =
    fcmCode === "INVALID_ARGUMENT" &&
    error.message === "The registration token is not a valid FCM registration token";
  if (status === 404) {
    // A bare NOT_FOUND can also mean the project or endpoint is wrong.
    return fcmCode === "UNREGISTERED" ||
      (fcmCode === undefined && error.status === "NOT_FOUND" && tokenFieldOnly)
      ? 410
      : 503;
  }
  if (
    error.status === "INVALID_ARGUMENT" &&
    (fcmCode === undefined || fcmCode === "INVALID_ARGUMENT")
  ) {
    if (tokenFieldOnly || (fields.length === 0 && invalidTokenMessage)) return 410;
    if (fields.length > 0) return 400;
  }
  return 503;
}

/** Create a sender that caches credentials in memory and makes at most one send per invocation. */
export function createProviderSender(env: ProviderEnv, send = fetch, now = Date.now) {
  let apnsToken: { value: Promise<string>; refreshAt: number } | undefined;
  let fcmToken: { value: string; refreshAt: number } | undefined;

  async function apnsAuthorization(time: number): Promise<string> {
    if (!apnsToken || time >= apnsToken.refreshAt) {
      // Share the local crypto operation so concurrent requests use the same JWT.
      apnsToken = {
        value: signJwt(env.APNS_PRIVATE_KEY, "ES256", env.APNS_KEY_ID, {
          iss: env.APNS_TEAM_ID,
          iat: Math.floor(time / 1000),
        }),
        refreshAt: time + APNS_REFRESH_MS,
      };
    }
    const current = apnsToken;
    try {
      return await current.value;
    } catch (error) {
      if (apnsToken === current) apnsToken = undefined;
      throw error;
    }
  }

  async function fcmAuthorization(time: number, signal: AbortSignal): Promise<string> {
    if (fcmToken && time < fcmToken.refreshAt) return fcmToken.value;
    const account = object(JSON.parse(env.FCM_SERVICE_ACCOUNT_JSON));
    const { client_email: email, private_key: pem, private_key_id: keyId } = account;
    if (typeof email !== "string" || typeof pem !== "string" || typeof keyId !== "string") {
      throw new Error("Invalid Firebase service-account configuration");
    }
    const iat = Math.floor(time / 1000);
    const assertion = await signJwt(pem, "RS256", keyId, {
      iss: email,
      scope: FCM_SCOPE,
      aud: GOOGLE_TOKEN_URL,
      iat,
      exp: iat + 3600,
    });
    const response = await send(GOOGLE_TOKEN_URL, {
      method: "POST",
      body: new URLSearchParams({
        grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer",
        assertion,
      }),
      redirect: "manual",
      signal,
    });
    if (!response.ok) {
      discardBody(response);
      throw new Error("Google OAuth rejected the grant");
    }
    const { access_token: token, expires_in: expiresIn } = await responseJson(response);
    if (
      typeof token !== "string" ||
      !/^[\x21-\x7e]+$/.test(token) ||
      typeof expiresIn !== "number" ||
      !Number.isSafeInteger(expiresIn) ||
      expiresIn <= 0
    ) {
      throw new Error("Invalid Google OAuth token response");
    }
    // Cache only the settled token. A Worker fetch belongs to the request that starts it.
    fcmToken = {
      value: token,
      refreshAt: time + (expiresIn - Math.min(30, expiresIn / 10)) * 1000,
    };
    return token;
  }

  return async function sendPush(payload: DeliveryPayload): Promise<ProviderOutcome> {
    const platform = "platform" in payload ? payload.platform : "apns";
    const signal = AbortSignal.timeout(PROVIDER_TIMEOUT_MS);
    const time = now();
    const headers = new Headers({ "Content-Type": "application/json" });
    let url: string;
    let body: unknown;
    try {
      if ("activityToken" in payload || payload.platform === "apns") {
        if (
          (env.APNS_HOST !== "api.push.apple.com" &&
            env.APNS_HOST !== "api.sandbox.push.apple.com") ||
          !/^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/.test(env.APNS_TOPIC) ||
          !/^[A-Z0-9]{10}$/.test(env.APNS_KEY_ID) ||
          !/^[A-Z0-9]{10}$/.test(env.APNS_TEAM_ID)
        ) {
          throw new Error("Invalid APNs configuration");
        }
        // Cloudflare's production origin proxy negotiates the HTTP/2 connection APNs requires.
        const token = "activityToken" in payload ? payload.activityToken : payload.deviceToken;
        url = `https://${env.APNS_HOST}/3/device/${token}`;
        headers.set("authorization", `bearer ${await apnsAuthorization(time)}`);
        if ("activityToken" in payload) {
          const { event, status, startedAt, timestamp } = payload;
          headers.set("apns-topic", `${env.APNS_TOPIC}.push-type.liveactivity`);
          headers.set("apns-push-type", "liveactivity");
          headers.set("apns-priority", status === "running" ? "5" : "10");
          body = {
            aps: {
              timestamp,
              event,
              "content-state": {
                name: "AgentRun",
                props: JSON.stringify({ status, startedAt }),
              },
              ...(event === "end" && {
                "dismissal-date": timestamp + LIVE_ACTIVITY_DISMISSAL_SECONDS,
              }),
              ...(status === "needs_action" && {
                alert: { title: "Input needed", body: "A run needs your action" },
              }),
            },
          };
        } else {
          const { title, deepLink, collapseId } = payload;
          headers.set("apns-topic", env.APNS_TOPIC);
          headers.set("apns-push-type", "alert");
          // The signed contract already requires 43 ASCII bytes, below APNs' 64-byte limit.
          headers.set("apns-collapse-id", collapseId);
          body = { aps: { alert: { title } }, deepLink };
        }
      } else {
        if (!/^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(env.FCM_PROJECT_ID)) {
          throw new Error("Invalid Firebase project ID");
        }
        url = `https://fcm.googleapis.com/v1/projects/${env.FCM_PROJECT_ID}/messages:send`;
        headers.set("authorization", `Bearer ${await fcmAuthorization(time, signal)}`);
        if ("runId" in payload) {
          const { runId, status, sequence } = payload;
          // Data-only messages reach the native service even with no JS runtime.
          body = {
            message: {
              token: payload.deviceToken,
              data: { agentRunId: runId, status, sequence: String(sequence) },
              android: {
                collapse_key: runId,
                priority: status === "running" ? "normal" : "high",
                ttl: "900s",
              },
            },
          };
        } else {
          const { deviceToken, title, deepLink, collapseId } = payload;
          body = {
            message: {
              token: deviceToken,
              notification: { title },
              data: { deepLink },
              android: { collapse_key: collapseId },
              apns: { headers: { "apns-collapse-id": collapseId } },
            },
          };
        }
      }
    } catch {
      console.warn("push_gateway_credentials_failed", platform);
      return 503;
    }
    try {
      const response = await send(url, {
        method: "POST",
        headers,
        body: JSON.stringify(body),
        redirect: "manual",
        signal,
      });
      const outcome = await (platform === "apns" ? apnsOutcome(response) : fcmOutcome(response));
      if (outcome === 503)
        console.warn("push_gateway_provider_rejected", platform, response.status);
      return outcome;
    } catch {
      // Fetch errors and upstream diagnostics can contain the token, URL, or payload.
      console.warn("push_gateway_provider_unreachable", platform);
      return 503;
    }
  };
}
