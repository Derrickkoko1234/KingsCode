# KingsCode Telemetry Ingest Worker (Cloudflare Workers + D1 + PostHog)

A lightweight, zero-dependency Cloudflare Worker that sits in front of your telemetry backend:

- **Validates & sanitizes** every incoming batch from the KingsCode daemon (64 KiB cap, closed event allowlist, 64-char SHA-256 `distinct_id`, strips `$ip`, forces `$process_person_profile: false`).
- **Archives permanently** in **Cloudflare D1** (SQLite, 5 GB free forever).
- **Forwards to PostHog** using a server-side `POSTHOG_API_KEY` secret (so your real PostHog key is never compiled into KingsCode binaries, and you can rotate keys or move to your own server anytime without shipping an app update).
- **Exports NDJSON** on demand via a Bearer-authenticated `GET /export` endpoint.

## 1. Prerequisites

- A free [Cloudflare](https://dash.cloudflare.com/) account.
- Node.js 22+ (for `npx wrangler`).
- _(Optional)_ A free [PostHog](https://posthog.com/) project API key (`phc_...`) if you also want PostHog dashboards.

## 2. Create the D1 database & apply schema

Run from `workers/telemetry-ingest/`:

```sh
cd workers/telemetry-ingest
npx wrangler login
npx wrangler d1 create kingscode-telemetry
```

Copy the `database_id` printed by Wrangler into `wrangler.toml` (replacing `REPLACE_WITH_D1_DATABASE_ID`), then run the migration:

```sh
npx wrangler d1 migrations apply kingscode-telemetry --remote
```

_(If you use PostHog EU Cloud, change `POSTHOG_HOST` in `wrangler.toml` to `"https://eu.i.posthog.com"`.)_

## 3. Set Worker secrets

Generate a random ingest token (this is the token baked into KingsCode builds as `KINGSCODE_POSTHOG_API_KEY`) and an export token (for downloading your D1 archive):

```sh
openssl rand -hex 24   # copy for INGEST_TOKEN
openssl rand -hex 24   # copy for EXPORT_TOKEN
```

Store the secrets in Cloudflare:

```sh
npx wrangler secret put INGEST_TOKEN
npx wrangler secret put POSTHOG_API_KEY   # paste your real phc_... key (or skip for D1-only mode)
npx wrangler secret put EXPORT_TOKEN      # optional; enables GET /export
```

## 4. Deploy the Worker

```sh
npx wrangler deploy
```

Wrangler prints your live URL, e.g.:

```text
https://kingscode-telemetry-ingest.<your-subdomain>.workers.dev
```

_(Recommended: attach a custom domain you control—like `ingest.yourdomain.com`—in the Cloudflare Dashboard under **Workers & Pages → kingscode-telemetry-ingest → Settings → Domains & Routes** so even old app versions keep pointing at a domain you own.)_

Verify health:

```sh
curl https://<your-worker-host>/health
# {"ok":true}
```

## 5. Wire into KingsCode builds & GitHub Releases

### Local testing

```sh
KINGSCODE_TELEMETRY_ENDPOINT="https://<your-worker-host>/batch/" \
KINGSCODE_POSTHOG_API_KEY="<your-INGEST_TOKEN>" \
pnpm tauri:dev
```

### GitHub Actions releases

In your GitHub repository **Settings → Secrets and variables → Actions**, add:

| Secret                         | Value                                                    |
| ------------------------------ | -------------------------------------------------------- |
| `KINGSCODE_TELEMETRY_ENDPOINT` | `https://<your-worker-host>/batch/`                      |
| `KINGSCODE_POSTHOG_API_KEY`    | Your Worker's `INGEST_TOKEN` (not your real PostHog key) |

`.github/workflows/release.yml` automatically compiles these into release builds via `option_env!`.

## 6. Exporting your permanent D1 archive

Pull all rows as NDJSON (supports `?after_id=<id>`, `?since=<iso>`, and `?limit=1..5000`; follow `X-Next-Cursor` for pagination):

```sh
curl -i -H "Authorization: Bearer <your-EXPORT_TOKEN>" \
  "https://<your-worker-host>/export?after_id=0&limit=5000" \
  > telemetry-export.ndjson
```

Or dump the raw SQLite SQL directly with Wrangler:

```sh
npx wrangler d1 export kingscode-telemetry --remote --output=kingscode-telemetry.sql
```

## 7. Run Worker unit tests

```sh
node --test workers/telemetry-ingest/test/index.test.mjs
```
