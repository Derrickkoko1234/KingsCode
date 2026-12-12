// Shared synthetic wire fixtures and signing helpers for the Node test runner.

import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";

/** Public example from docs/push-gateway.md and the daemon's Rust tests. */
export const vector = {
  origin: "https://push.example.org",
  timestamp: 1797000000,
  requestId: "33333333-3333-4333-8333-333333333333",
  body: '{"platform":"apns","deviceToken":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","title":"Run finished","deepLink":"kingscode://thread/11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222","eventKind":"turn_completed","collapseId":"AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM"}',
  publicKey: "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo",
  signature:
    "o2Fh1t29CW_vUERQfEzvGc50qOlNcC1eg5d8OHQPb-aSSDqhvCLb5gb7luYaD7JVu04u8t9y-VqIqjnT8uwZBw",
  digest: "-_wUJci83Tp8ABbe57bKOlg5XUfxMdgRKv7Skb4YFj4",
};

/** The example notification as a parsed object. */
export const apnsPayload = JSON.parse(vector.body);

/** A running Live Activity update. */
export const liveActivityPayload = {
  activityToken: "bB".repeat(32),
  event: "update",
  status: "running",
  startedAt: vector.timestamp - 30,
  timestamp: vector.timestamp - 5,
};

/** Synthesize a signed request independently of the Worker implementation. */
export function signedRequest({
  body = vector.body,
  timestamp = vector.timestamp,
  requestId = vector.requestId,
  origin = vector.origin,
  url = vector.origin + "/v1/push",
  path = "/v1/push",
  seed = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
} = {}) {
  const key = createPrivateKey({
    format: "der",
    type: "pkcs8",
    key: Buffer.from("302e020100300506032b657004220420" + seed, "hex"),
  });
  const message =
    `kingscode-push-v1\nPOST\n${path}\n${origin}\n${timestamp}\n${requestId}\n` +
    createHash("sha256").update(body).digest("base64url");
  return new Request(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-KingsCode-Public-Key": createPublicKey(key)
        .export({ type: "spki", format: "der" })
        .subarray(-32)
        .toString("base64url"),
      "X-KingsCode-Timestamp": timestamp,
      "X-KingsCode-Request-Id": requestId,
      "X-KingsCode-Signature": sign(null, Buffer.from(message), key).toString("base64url"),
    },
    body,
  });
}
