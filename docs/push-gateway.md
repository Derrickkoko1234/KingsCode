# Push gateway HTTP contract v1

The KingsCode daemon sends a push to the gateway for each active, paired client with a registered APNs or FCM token. The gateway uses KingsCode's app credentials to forward the alert. The daemon enables this channel when its `outboundNotifications.gatewayUrl` setting contains an HTTPS origin. The empty default disables delivery.

## Request

Send `POST /v1/push` to the configured origin, with no query string. Redirects are disabled. Headers are case-insensitive.

| Header                   | Value                                                                                                |
| ------------------------ | ---------------------------------------------------------------------------------------------------- |
| `Content-Type`           | `application/json`                                                                                   |
| `X-KingsCode-Public-Key` | Raw 32-byte Ed25519 public key, unpadded base64url                                                   |
| `X-KingsCode-Timestamp`  | UTC Unix seconds as a decimal integer, with no padding or plus sign                                  |
| `X-KingsCode-Request-Id` | Lowercase hyphenated UUIDv4, unique for one alert delivery to one registration and reused on retries |
| `X-KingsCode-Signature`  | Raw 64-byte Ed25519 signature, unpadded base64url                                                    |

The JSON body contains these six required string fields.

| Field         | Meaning                                                                                                                                                                     |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `platform`    | `apns` or `fcm`                                                                                                                                                             |
| `deviceToken` | Raw device token for that provider. APNs tokens are 32–512 hex characters, with even length. FCM tokens are 16–4096 ASCII letters, digits, underscores, hyphens and colons. |
| `title`       | The fixed title for the event kind below                                                                                                                                    |
| `deepLink`    | `kingscode://thread/<environmentId>/<threadId>` with lowercase hyphenated UUIDs, or `kingscode:///` to open the inbox when a thread link is unavailable                     |
| `eventKind`   | One of the event kinds below                                                                                                                                                |
| `collapseId`  | 32 bytes encoded as unpadded base64url (43 ASCII characters). Stable per daemon event across registrations and retries, usable as a provider collapse ID where supported.   |

| Event kind             | Title            |
| ---------------------- | ---------------- |
| `approval_requested`   | Approval needed  |
| `user_input_requested` | Input needed     |
| `secret_requested`     | Secret needed    |
| `turn_completed`       | Run finished     |
| `turn_failed`          | Run failed       |
| `bot_notification`     | Bot notification |

The only alert metadata leaving the daemon is the event kind, fixed title, collapse ID, and route. Notification text, thread and project titles, prompts, code, tool I/O, and secret request details and values stay on the daemon. The token is needed to route the push. The route identifies an environment and thread and grants no access. Mobile still authenticates when opening it. Validate the title against the event kind and the route against the specified format before forwarding. The mobile notification data must carry `deepLink` unchanged.

## Signature and replay protection

Compute SHA-256 over the exact UTF-8 bytes in the HTTP request body, before parsing JSON. Encode the digest as unpadded base64url. Construct the signed UTF-8 message as seven lines separated by LF (`0x0a`), with no trailing LF.

1. Literal `kingscode-push-v1`
2. Literal `POST`
3. Literal `/v1/push`
4. The gateway's canonical public HTTPS origin, such as `https://push.example.org`. Use the URL origin serialization, with a lowercase ASCII hostname, no path or trailing slash, and a port only when non-default. Use the effective public origin from the trusted request context or gateway configuration.
5. Exact `X-KingsCode-Timestamp` value
6. Exact `X-KingsCode-Request-Id` value
7. Base64url body digest

Verify the Ed25519 signature with the supplied raw public key. Enforce a maximum absolute clock skew of 300 seconds on every request, including retries. Reject malformed, missing, or repeated authentication headers. The gateway identity for a sender is the supplied verified key. The gateway requires no account or prior key registration. A valid signature proves the sender controls that key and binds the destination, method, path, timestamp, request ID, and body. Any holder of an Ed25519 key can sign a request, so possession alone proves neither official daemon provenance nor device ownership. A sender must also know the opaque device token. Use HTTPS, validate payloads strictly, rate-limit requests, and exclude device tokens, deep links, and bodies from request logs.

For valid requests, atomically track `(verified public key, request ID)` and the body digest across gateway instances. Reject a reused ID with a different digest. Coalesce requests for the same ID while forwarding is in progress, or respond `503` without starting a second provider request. Return the recorded terminal outcome for a duplicate. A transient provider failure may release the in-progress state so the same ID can try again. Retain replay records for at least 10 minutes from the most recent accepted signature for each ID. Store only the key, request ID, body digest, timestamps and outcome. A provider accepting a push before a gateway crash or ambiguous timeout can still yield a duplicate. Use the supplied collapse ID where the provider supports it.

### Worked signature example

The body below is a single line with no trailing newline.

```text
{"platform":"apns","deviceToken":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","title":"Run finished","deepLink":"kingscode://thread/11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222","eventKind":"turn_completed","collapseId":"AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM"}
```

The exact message to sign is below, with the last line ending at `j4`.

```text
kingscode-push-v1
POST
/v1/push
https://push.example.org
1797000000
33333333-3333-4333-8333-333333333333
-_wUJci83Tp8ABbe57bKOlg5XUfxMdgRKv7Skb4YFj4
```

Expected headers using the public Ed25519 test-vector seed `9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60`. Use the example timestamp as the verifier's clock for this fixture.

```http
Content-Type: application/json
X-KingsCode-Public-Key: 11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo
X-KingsCode-Timestamp: 1797000000
X-KingsCode-Request-Id: 33333333-3333-4333-8333-333333333333
X-KingsCode-Signature: o2Fh1t29CW_vUERQfEzvGc50qOlNcC1eg5d8OHQPb-aSSDqhvCLb5gb7luYaD7JVu04u8t9y-VqIqjnT8uwZBw
```

## Responses and retries

The daemon uses only status codes and the unregistered-token marker. The response body can be empty and should never echo the request.

| Response                                                | Gateway meaning and daemon action                                                                                                                                                                                                                    |
| ------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `204 No Content`                                        | The provider accepted the push, or this request ID previously succeeded. Any 2xx ends delivery successfully.                                                                                                                                         |
| `400 Bad Request`                                       | Malformed or unsupported payload. Stop delivery and keep the token.                                                                                                                                                                                  |
| `401 Unauthorized`                                      | Missing or invalid signature or timestamp outside the allowed window. Stop delivery and keep the token.                                                                                                                                              |
| `409 Conflict`                                          | This sender already used the request ID with different body bytes. Stop delivery and keep the token.                                                                                                                                                 |
| `410 Gone` with `X-KingsCode-Error: token_unregistered` | The provider definitively rejected this exact token as invalid or unregistered for the correctly configured app. Stop and remove the matching registration if it has not been replaced. Use this status and header only for definitive token errors. |
| `429 Too Many Requests`                                 | Gateway rate limit. Stop delivery and keep the token.                                                                                                                                                                                                |
| `500`–`599`                                             | Transient error. Retry and keep the token. Use `503` for temporary provider failures, upstream throttling, and in-progress duplicates.                                                                                                               |
| Other status                                            | Stop delivery and keep the token.                                                                                                                                                                                                                    |

Each HTTP attempt has a five-second timeout. The daemon retries 5xx and timeouts after one second and then two seconds, for at most three attempts. It signs a fresh timestamp each time using the same request ID and body. Other transport failures end the attempt. A client that loses authorization or replaces its token before a retry is no longer a destination for that attempt. Already transmitted requests may still arrive.

## Live Activity updates

Send `POST /v1/live-activity` to the same configured HTTPS origin, with no query string. Use the same five request headers and seven-line Ed25519 signature with `/v1/live-activity` as line 3. Both endpoints share the 300-second signature window, the per-key request ID namespace and rate limit, and the response and retry rules above.

For ActivityKit, the JSON body contains exactly these five fields.

| Field           | Meaning                                                                      |
| --------------- | ---------------------------------------------------------------------------- |
| `activityToken` | APNs Live Activity token, 32–512 hex characters with even length.            |
| `event`         | `update` or `end`.                                                           |
| `status`        | `running` or `needs_action` for `update`. `completed` or `failed` for `end`. |
| `startedAt`     | Integer Unix seconds when the run started.                                   |
| `timestamp`     | Integer Unix seconds for the content update.                                 |

The gateway sends the update to APNs at `/3/device/<activityToken>` with `apns-push-type: liveactivity` and `apns-topic: <APNS_TOPIC>.push-type.liveactivity`. Priority is `5` for `running` and `10` for `needs_action` and `end`.

The APNs payload contains an `aps` object with `timestamp`, `event`, and `content-state`. The content state contains `name` set to `AgentRun` and `props` set to a JSON string with exactly `status` and `startedAt`. For `end`, the gateway adds `dismissal-date` to `aps` using `timestamp + 900` seconds. For `needs_action`, it adds an `alert` with title `Input needed` and body `A run needs your action`.

Thread titles, prompts, project names, and tool output stay on the machine. The daemon removes the matching registration after a successful `end` or after a `410 Gone` with `X-KingsCode-Error: token_unregistered`. APNs `Unregistered` and `ExpiredToken` responses use that marker.

### Android ongoing notifications

On Android the app registers `fcm:` followed by a random 32-character lowercase hex notification ID on the paired client's existing live-activity route. The daemon resolves that client's current FCM token separately and rechecks its generation before each attempt.

The signed `/v1/live-activity` body has exactly five fields for Android.

| Field | Meaning |
| --- | --- |
| `platform` | `fcm` |
| `deviceToken` | Same token format as an FCM alert |
| `runId` | Notification ID without the `fcm:` prefix |
| `status` | `running`, `needs_action`, `completed` or `failed` |
| `sequence` | Nonnegative safe integer from the thread event stream |

The gateway sends a data-only FCM message with `agentRunId`, `status` and decimal `sequence`, collapsed by run ID with a 15-minute TTL. The native service updates only an existing ongoing notification and ignores stale sequences. Its tap target stays on the device. Delivery while the app is closed depends on Android and FCM. The daemon removes the run registration on accepted completion or failure, and removes the matching device token generation on confirmed unregistration.

## Direct ntfy delivery

The optional `outboundNotifications.webhookUrl` points to a full HTTP(S) ntfy topic URL. Its POST has the generic alert title as the plain-text body and in `Title`. `Click` carries the deep link and `Tags` carries the event kind. The daemon retries 5xx and timeouts on the same schedule as push. If a timeout occurs after ntfy accepts a message, the retry may create another notification. [ntfy publish API](https://docs.ntfy.sh/publish/)
