# KingsCode Push Gateway Worker (Cloudflare Workers + APNs + FCM)

The gateway accepts signed daemon requests at `POST /v1/push` and forwards a fixed title and deep link to APNs or FCM. It accepts `POST /v1/live-activity` to update or end an iOS Live Activity through APNs, using a status and timestamps. Both endpoints share replay protection and rate limits in a SQLite-backed Durable Object per verified public key. [Live Activity wire contract](../../docs/push-gateway.md#live-activity-updates)

- **Retries** with matching bytes reuse the terminal result, or receive `503` while the first send is in progress. Alarms expire records ten minutes after the last accepted request for that ID.
- **Rate limiting** uses the same object and transaction as replay admission. Each public key can burst up to 60 provider attempts and regains one attempt per second. Provider retries count toward the limit. Recorded duplicates and conflicts take no provider capacity.
- **Storage and logs** contain no device tokens, deep links, bodies, or signatures. Replay state contains the sender identity, request ID, digest, expiry and outcome. The rate limiter stores a refill timestamp. Leave invocation and subrequest tracing off because APNs puts the token in the outbound URL.

## 1. Prerequisites

- A Cloudflare account with Workers and SQLite-backed Durable Objects.
- An Apple Developer account, an APNs authentication key (`.p8`), its key ID and team ID, and the bundle ID of the push-enabled KingsCode build.
- A Firebase project for the KingsCode Android build, the Firebase Cloud Messaging API enabled, and a service-account JSON key with permission to send FCM messages to that project.
- Node.js 22.18 or later and the repository's pnpm version for local checks.

## 2. Set public configuration

Edit `wrangler.toml` in this directory before deploying.

| Variable         | Value                                                                                                                                                                 |
| ---------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GATEWAY_ORIGIN` | The public HTTPS origin the daemon will use, such as `https://push.example.org`. Use the actual Cloudflare custom domain or `workers.dev` origin.                     |
| `APNS_TOPIC`     | The app's Apple bundle ID. The gateway appends `.push-type.liveactivity` for Live Activity sends.                                                                     |
| `APNS_HOST`      | `api.push.apple.com` for distribution builds or `api.sandbox.push.apple.com` for development tokens. Use separate gateway deployments for separate APNs environments. |
| `FCM_PROJECT_ID` | The Firebase project ID for the build that registered the token.                                                                                                      |

Confirm the topic and APNs environment with the intended signed build. For Live Activities, the APNs authentication key must allow the `liveactivity` push type for `<APNS_TOPIC>.push-type.liveactivity`. Apple can report `BadDeviceToken` when a valid token is sent to the wrong environment, so the gateway answers it with `400` and the daemon keeps the token; only `Unregistered`, `ExpiredToken` and a bare `410` remove a registration.

## 3. Set Worker secrets

Run from the repository root. Keep the credential files outside the checkout.

```sh
cd workers/push-gateway
npx wrangler login
npx wrangler secret put APNS_PRIVATE_KEY < /path/to/AuthKey.p8
npx wrangler secret put APNS_KEY_ID
npx wrangler secret put APNS_TEAM_ID
npx wrangler secret put FCM_SERVICE_ACCOUNT_JSON < /path/to/service-account.json
```

## 4. Deploy and connect the daemon

```sh
npx wrangler deploy
```

Wrangler applies the Durable Object migration. Attach the custom domain in Cloudflare if you configured one. Set the daemon setting `outboundNotifications.gatewayUrl` to the same bare HTTPS origin as `GATEWAY_ORIGIN`. Pair a signed mobile build with the daemon, register its native push token, and trigger an enabled notification event to verify receipt and the tap route. Leave the setting empty to disable delivery.

## 5. Local checks

Run from the repository root. Tests use generated signing keys, local SQLite, and mocked provider fetches.

```sh
npx -y pnpm@12.21.0 --filter @kingscode/push-gateway typecheck
npx -y pnpm@12.21.0 --filter @kingscode/push-gateway lint
npx -y pnpm@12.21.0 --filter @kingscode/push-gateway test
```

## Threat model

A signature proves control of the supplied Ed25519 key and binds the destination and request bytes. Any key holder can sign a request, so the signature alone establishes neither daemon provenance nor device ownership. A sender must also know the opaque device token. An upstream timeout or a crash after provider acceptance can still produce a duplicate on retry. The supplied collapse ID helps where the provider honors it. FCM may ignore custom Android collapse keys on messages with a top-level notification. [Daemon wire contract](../../docs/push-gateway.md#signature-and-replay-protection) · [FCM collapse behavior](https://firebase.google.com/docs/cloud-messaging/customize-messages/collapsible-message-types)
