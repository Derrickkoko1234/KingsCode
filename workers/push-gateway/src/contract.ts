// Parse the daemon wire contract and verify its signature over the original body bytes.

import { ed25519 } from "@noble/curves/ed25519";

/** The signed endpoint for alert notifications. */
export const PUSH_PATH = "/v1/push";
/** The signed endpoint for Live Activity updates and endings. */
export const LIVE_ACTIVITY_PATH = "/v1/live-activity";
/** How long ended Live Activities remain visible, in seconds. */
export const LIVE_ACTIVITY_DISMISSAL_SECONDS = 900;
type PushPath = typeof PUSH_PATH | typeof LIVE_ACTIVITY_PATH;
const MAX_BODY_BYTES = 32 * 1024; // Fits even a fully JSON-escaped 4096-character FCM token.
const CLOCK_SKEW_SECONDS = 300;
const UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const REQUEST_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const FCM_TOKEN = /^[A-Za-z0-9_:-]{16,4096}$/;
const THREAD_LINK = new RegExp(`^kingscode://thread/${UUID}/${UUID}$`);
const TITLES = {
  approval_requested: "Approval needed",
  user_input_requested: "Input needed",
  secret_requested: "Secret needed",
  turn_completed: "Run finished",
  turn_failed: "Run failed",
  bot_notification: "Bot notification",
};
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

/** The six fields the gateway accepts from the daemon. */
export interface PushPayload {
  platform: "apns" | "fcm";
  deviceToken: string;
  title: string;
  deepLink: string;
  eventKind: keyof typeof TITLES;
  collapseId: string;
}

/** ActivityKit state sent by the daemon, with timestamps in Unix seconds. */
export type LiveActivityPayload = {
  activityToken: string;
  startedAt: number;
  timestamp: number;
} & (
  | { event: "update"; status: "running" | "needs_action" }
  | { event: "end"; status: "completed" | "failed" }
);

/** Android addresses an existing notification by its random ID, never a thread URL. */
type AndroidRunPayload = {
  platform: "fcm";
  deviceToken: string;
  runId: string;
  status: LiveActivityPayload["status"];
  sequence: number;
};

/** A validated alert or Live Activity payload ready for delivery. */
export type DeliveryPayload = PushPayload | LiveActivityPayload | AndroidRunPayload;

interface VerifiedDelivery {
  publicKey: string;
  requestId: string;
  digest: string;
  payload: DeliveryPayload;
}

/** Encode digest, key, or JWT bytes without padding. */
export function base64Url(bytes: Uint8Array): string {
  return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replace(/=+$/, "");
}

function decodeBase64Url(value: string, size: number) {
  if (value.length !== Math.ceil((size * 8) / 6) || !/^[A-Za-z0-9_-]+$/.test(value)) return null;
  const bytes = Uint8Array.from(atob(value.replaceAll("-", "+").replaceAll("_", "/")), (char) =>
    char.charCodeAt(0),
  );
  // The final character may encode unused bits. Round-trip to reject alternate encodings.
  return base64Url(bytes) === value ? bytes : null;
}

function outsideSkew(timestamp: string, now: number): boolean {
  return Math.abs(Math.floor(now / 1000) - Number(timestamp)) > CLOCK_SKEW_SECONDS;
}

function authentication(headers: Headers, now: number) {
  // Fetch combines repeated fields with commas, which none of these grammars accepts.
  const publicKey = headers.get("X-KingsCode-Public-Key") ?? "";
  const timestamp = headers.get("X-KingsCode-Timestamp") ?? "";
  const requestId = headers.get("X-KingsCode-Request-Id") ?? "";
  const signature = decodeBase64Url(headers.get("X-KingsCode-Signature") ?? "", 64);
  const keyBytes = decodeBase64Url(publicKey, 32);
  if (
    !keyBytes ||
    !signature ||
    !REQUEST_ID.test(requestId) ||
    !/^(0|[1-9][0-9]{0,15})$/.test(timestamp) ||
    !Number.isSafeInteger(Number(timestamp)) ||
    outsideSkew(timestamp, now)
  ) {
    return null;
  }
  return { publicKey, timestamp, requestId, keyBytes, signature };
}

/** Serialize the configured HTTPS origin exactly as the daemon does. */
export function canonicalOrigin(value: string): string {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.href !== `${url.origin}/`) {
    throw new Error("Expected a bare HTTPS gateway origin");
  }
  return url.origin;
}

async function readBody(request: Request) {
  const contentLength = request.headers.get("Content-Length");
  if (
    request.headers.get("Content-Type")?.toLowerCase() !== "application/json" ||
    request.headers.has("Content-Encoding") ||
    !request.body ||
    (contentLength !== null &&
      (!/^[0-9]+$/.test(contentLength) || Number(contentLength) > MAX_BODY_BYTES))
  ) {
    return null;
  }
  const reader = request.body.getReader();
  const bytes = new Uint8Array(MAX_BODY_BYTES);
  let length = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (length + value.byteLength > MAX_BODY_BYTES) {
        // Return promptly even if the client continues sending.
        void reader.cancel().catch(() => undefined);
        return null;
      }
      bytes.set(value, length);
      length += value.byteLength;
    }
    if (contentLength !== null && Number(contentLength) !== length) return null;
    return bytes.subarray(0, length);
  } catch {
    return null;
  } finally {
    reader.releaseLock();
  }
}

function isApnsToken(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-fA-F]{32,512}$/.test(value) && value.length % 2 === 0;
}

function parsePayload(bytes: Uint8Array, path: PushPath): DeliveryPayload | null {
  let json: string;
  let value: unknown;
  try {
    json = decoder.decode(bytes);
    value = JSON.parse(json);
  } catch {
    return null;
  }
  if (!value || typeof value !== "object") return null;
  // JSON.parse keeps the last duplicate member. Count the expected keys and string values.
  const stringCount = json.match(/"(?:[^"\\]|\\.)*"/gs)?.length;
  if (path === LIVE_ACTIVITY_PATH) {
    if (Object.keys(value).length !== 5) return null;
    if ("runId" in value) {
      const { platform, deviceToken, runId, status, sequence } =
        value as Partial<AndroidRunPayload>;
      if (
        stringCount !== 9 ||
        platform !== "fcm" ||
        typeof deviceToken !== "string" ||
        !FCM_TOKEN.test(deviceToken) ||
        typeof runId !== "string" ||
        !/^[0-9a-f]{32}$/.test(runId) ||
        (status !== "running" &&
          status !== "needs_action" &&
          status !== "completed" &&
          status !== "failed") ||
        typeof sequence !== "number" ||
        !Number.isSafeInteger(sequence) ||
        sequence < 0
      )
        return null;
      return { platform, deviceToken, runId, status, sequence };
    }
    if (stringCount !== 8) return null;
    return parseLiveActivity(value);
  }
  if (Object.keys(value).length !== 6 || stringCount !== 12) return null;
  const { platform, deviceToken, title, deepLink, eventKind, collapseId } =
    value as Partial<PushPayload>;
  if (
    (platform !== "apns" && platform !== "fcm") ||
    typeof deviceToken !== "string" ||
    !(platform === "apns" ? isApnsToken(deviceToken) : FCM_TOKEN.test(deviceToken)) ||
    typeof eventKind !== "string" ||
    !Object.hasOwn(TITLES, eventKind) ||
    title !== TITLES[eventKind] ||
    typeof deepLink !== "string" ||
    (deepLink !== "kingscode:///" && !THREAD_LINK.test(deepLink)) ||
    typeof collapseId !== "string" ||
    !decodeBase64Url(collapseId, 32)
  ) {
    return null;
  }
  return { platform, deviceToken, title, deepLink, eventKind, collapseId };
}

function parseLiveActivity(value: object): LiveActivityPayload | null {
  const { activityToken, event, status, startedAt, timestamp } =
    value as Partial<LiveActivityPayload>;
  if (
    !isApnsToken(activityToken) ||
    typeof startedAt !== "number" ||
    !Number.isSafeInteger(startedAt) ||
    typeof timestamp !== "number" ||
    !Number.isSafeInteger(timestamp)
  ) {
    return null;
  }
  if (event === "update" && (status === "running" || status === "needs_action")) {
    return { activityToken, event, status, startedAt, timestamp };
  }
  if (
    event === "end" &&
    (status === "completed" || status === "failed") &&
    Number.isSafeInteger(timestamp + LIVE_ACTIVITY_DISMISSAL_SECONDS)
  ) {
    return { activityToken, event, status, startedAt, timestamp };
  }
  return null;
}

/** Return the authenticated delivery or the contract's rejection status. */
export async function verifyDelivery(
  request: Request,
  origin: string,
  path: PushPath,
  now = Date.now,
): Promise<VerifiedDelivery | 400 | 401> {
  const auth = authentication(request.headers, now());
  if (!auth) return 401;
  const bytes = await readBody(request);
  if (!bytes) return 400;
  if (outsideSkew(auth.timestamp, now())) return 401; // A slow upload can cross the skew boundary.
  const digest = base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
  const message = [
    "kingscode-push-v1",
    "POST",
    path,
    origin,
    auth.timestamp,
    auth.requestId,
    digest,
  ].join("\n");
  try {
    const key = await crypto.subtle.importKey("raw", auth.keyBytes, "Ed25519", false, ["verify"]);
    if (!(await crypto.subtle.verify("Ed25519", key, auth.signature, encoder.encode(message)))) {
      return 401;
    }
    // Some WebCrypto implementations accept signatures for weak public keys with no secret.
    const point = ed25519.ExtendedPoint.fromHex(auth.keyBytes);
    if (point.isSmallOrder() || !point.isTorsionFree()) return 401;
  } catch {
    return 401;
  }
  const payload = parsePayload(bytes, path);
  if (!payload) return 400;
  return { publicKey: auth.publicKey, requestId: auth.requestId, digest, payload };
}

/** Build the daemon's status-only response, adding the removal marker only for a definitive error. */
export function pushResponse(status: number): Response {
  return new Response(null, {
    status,
    headers: status === 410 ? { "X-KingsCode-Error": "token_unregistered" } : undefined,
  });
}
