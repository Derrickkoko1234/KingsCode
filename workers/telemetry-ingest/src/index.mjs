/**
 * Hybrid Cloudflare Worker telemetry ingest proxy for KingsCode.
 *
 * Accepts PostHog-compatible `/batch/` payloads from the KingsCode daemon,
 * enforces payload size bounds, optional `INGEST_TOKEN` authentication, and
 * closed event/distinct_id validation, strips client IP metadata, archives
 * events permanently to Cloudflare D1 (SQLite), and optionally forwards them
 * to PostHog Cloud using a server-side `POSTHOG_API_KEY` secret.
 */

const MAX_BODY_BYTES = 64 * 1024;
const MAX_EVENTS_PER_BATCH = 50;
const MAX_PROPERTIES_JSON_BYTES = 4096;
const DEFAULT_POSTHOG_HOST = "https://us.i.posthog.com";
const DEFAULT_EXPORT_LIMIT = 1000;
const MAX_EXPORT_LIMIT = 5000;

export const ALLOWED_EVENTS = new Set([
  "app.started",
  "app.session_ended",
  "provider.turn.completed",
  "thread.created",
  "feature.used",
  "onboarding.started",
  "onboarding.step_viewed",
  "onboarding.completed",
  "onboarding.skipped",
]);

const SHA256_HEX_RE = /^[0-9a-f]{64}$/;

const JSON_HEADERS = {
  "content-type": "application/json; charset=utf-8",
  "cache-control": "no-store",
};

function jsonResponse(body, status = 200, extraHeaders = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { ...JSON_HEADERS, ...extraHeaders },
  });
}

/**
 * Compares two secrets in constant time by hashing both inputs with SHA-256
 * first so differing lengths never leak timing information.
 */
async function timingSafeEqualString(left, right) {
  if (typeof left !== "string" || typeof right !== "string") {
    return false;
  }
  const encoder = new TextEncoder();
  const [leftDigest, rightDigest] = await Promise.all([
    crypto.subtle.digest("SHA-256", encoder.encode(left)),
    crypto.subtle.digest("SHA-256", encoder.encode(right)),
  ]);
  const leftBytes = new Uint8Array(leftDigest);
  const rightBytes = new Uint8Array(rightDigest);
  let diff = 0;
  for (let i = 0; i < leftBytes.length; i += 1) {
    diff |= leftBytes[i] ^ rightBytes[i];
  }
  return diff === 0;
}

/**
 * Reads a request body as UTF-8 while enforcing a hard byte cap even when
 * `Content-Length` is omitted or spoofed.
 */
async function readBoundedText(request, maxBytes) {
  const declaredLength = request.headers.get("content-length");
  if (declaredLength !== null) {
    const parsed = Number(declaredLength);
    if (Number.isFinite(parsed) && parsed > maxBytes) {
      return { ok: false, status: 413 };
    }
  }
  const buffer = await request.arrayBuffer();
  if (buffer.byteLength > maxBytes) {
    return { ok: false, status: 413 };
  }
  return { ok: true, text: new TextDecoder().decode(buffer) };
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function normalizeTimestamp(raw, fallbackIso) {
  if (raw === undefined || raw === null) {
    return fallbackIso;
  }
  if (typeof raw !== "string" || raw.trim().length === 0) {
    return null;
  }
  const parsedMs = Date.parse(raw);
  if (Number.isNaN(parsedMs)) {
    return null;
  }
  return new Date(parsedMs).toISOString();
}

function optionalShortString(value, maxLen = 64) {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > maxLen) {
    return null;
  }
  return trimmed;
}

/**
 * Validates and sanitizes an incoming batch item. Drops any client-supplied
 * `$ip` and enforces `$process_person_profile: false`.
 */
function sanitizeEvent(raw, receivedAtIso) {
  if (!isPlainObject(raw)) {
    return null;
  }
  if (typeof raw.event !== "string" || !ALLOWED_EVENTS.has(raw.event)) {
    return null;
  }
  if (typeof raw.distinct_id !== "string" || !SHA256_HEX_RE.test(raw.distinct_id)) {
    return null;
  }
  const timestamp = normalizeTimestamp(raw.timestamp, receivedAtIso);
  if (timestamp === null) {
    return null;
  }
  if (!isPlainObject(raw.properties)) {
    return null;
  }

  const sanitizedProperties = {};
  for (const [key, value] of Object.entries(raw.properties)) {
    if (key === "$ip") {
      continue;
    }
    sanitizedProperties[key] = value;
  }
  sanitizedProperties.$process_person_profile = false;

  const propertiesJson = JSON.stringify(sanitizedProperties);
  if (new TextEncoder().encode(propertiesJson).byteLength > MAX_PROPERTIES_JSON_BYTES) {
    return null;
  }

  return {
    event: raw.event,
    distinct_id: raw.distinct_id,
    timestamp,
    properties: sanitizedProperties,
    propertiesJson,
    appVersion: optionalShortString(sanitizedProperties.app_version),
    releaseChannel: optionalShortString(sanitizedProperties.release_channel, 32),
    os: optionalShortString(sanitizedProperties.os, 32),
    arch: optionalShortString(sanitizedProperties.arch, 32),
  };
}

function normalizePostHogBatchUrl(host) {
  const base = (host && host.trim().length > 0 ? host.trim() : DEFAULT_POSTHOG_HOST).replace(
    /\/+$/,
    "",
  );
  return base.endsWith("/batch") ? `${base}/` : `${base}/batch/`;
}

async function archiveBatchToD1(db, events, receivedAtIso) {
  const statement = db.prepare(
    `INSERT INTO telemetry_events (
      received_at,
      event_timestamp,
      event_name,
      distinct_id,
      app_version,
      release_channel,
      os,
      arch,
      properties_json
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  );
  const bound = events.map((item) =>
    statement.bind(
      receivedAtIso,
      item.timestamp,
      item.event,
      item.distinct_id,
      item.appVersion,
      item.releaseChannel,
      item.os,
      item.arch,
      item.propertiesJson,
    ),
  );
  await db.batch(bound);
}

async function forwardBatchToPostHog(fetchImpl, posthogHost, posthogApiKey, events) {
  const url = normalizePostHogBatchUrl(posthogHost);
  const payload = {
    api_key: posthogApiKey,
    batch: events.map((item) => ({
      event: item.event,
      distinct_id: item.distinct_id,
      timestamp: item.timestamp,
      properties: {
        ...item.properties,
        $ip: null,
        $process_person_profile: false,
      },
    })),
  };

  const response = await fetchImpl(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!response.ok) {
    throw new Error(`PostHog rejected batch with HTTP ${response.status}`);
  }
}

async function handleIngest(request, env, fetchImpl, nowIso) {
  const read = await readBoundedText(request, MAX_BODY_BYTES);
  if (!read.ok) {
    return jsonResponse({ error: "Payload too large" }, read.status);
  }

  let payload;
  try {
    payload = JSON.parse(read.text);
  } catch {
    return jsonResponse({ error: "Invalid JSON payload" }, 400);
  }

  if (!isPlainObject(payload)) {
    return jsonResponse({ error: "Payload must be a JSON object" }, 400);
  }

  const requiredToken = typeof env.INGEST_TOKEN === "string" ? env.INGEST_TOKEN.trim() : "";
  if (requiredToken.length > 0) {
    const provided = typeof payload.api_key === "string" ? payload.api_key : "";
    const authorized = await timingSafeEqualString(provided, requiredToken);
    if (!authorized) {
      return jsonResponse({ error: "Unauthorized" }, 401);
    }
  }

  if (!Array.isArray(payload.batch) || payload.batch.length === 0) {
    return jsonResponse({ error: "Batch must be a non-empty array" }, 400);
  }
  if (payload.batch.length > MAX_EVENTS_PER_BATCH) {
    return jsonResponse({ error: `Batch exceeds max size (${MAX_EVENTS_PER_BATCH})` }, 400);
  }

  const receivedAtIso = nowIso();
  const validEvents = [];
  for (const rawEvent of payload.batch) {
    const sanitized = sanitizeEvent(rawEvent, receivedAtIso);
    if (sanitized !== null) {
      validEvents.push(sanitized);
    }
  }
  if (validEvents.length === 0) {
    return jsonResponse({ error: "No valid telemetry events in batch" }, 400);
  }

  const hasD1 = Boolean(env.DB && typeof env.DB.prepare === "function");
  const posthogApiKey = typeof env.POSTHOG_API_KEY === "string" ? env.POSTHOG_API_KEY.trim() : "";
  const hasPostHog = posthogApiKey.length > 0;

  if (!hasD1 && !hasPostHog) {
    return jsonResponse({
      ok: true,
      accepted: validEvents.length,
      archived: false,
      forwarded: false,
    });
  }

  const [d1Result, posthogResult] = await Promise.allSettled([
    hasD1 ? archiveBatchToD1(env.DB, validEvents, receivedAtIso) : Promise.resolve(null),
    hasPostHog
      ? forwardBatchToPostHog(fetchImpl, env.POSTHOG_HOST, posthogApiKey, validEvents)
      : Promise.resolve(null),
  ]);

  const archived = hasD1 && d1Result.status === "fulfilled";
  const forwarded = hasPostHog && posthogResult.status === "fulfilled";

  if (!archived && !forwarded) {
    return jsonResponse({ error: "All telemetry sinks failed" }, 502);
  }

  return jsonResponse({
    ok: true,
    accepted: validEvents.length,
    archived,
    forwarded,
  });
}

async function handleExport(request, env, url) {
  const exportToken = typeof env.EXPORT_TOKEN === "string" ? env.EXPORT_TOKEN.trim() : "";
  if (exportToken.length === 0) {
    return jsonResponse({ error: "Not found" }, 404);
  }

  const authHeader = request.headers.get("authorization") ?? "";
  const providedToken = authHeader.startsWith("Bearer ") ? authHeader.slice(7).trim() : "";
  const authorized = await timingSafeEqualString(providedToken, exportToken);
  if (!authorized) {
    return jsonResponse({ error: "Unauthorized" }, 401);
  }

  if (!env.DB || typeof env.DB.prepare !== "function") {
    return jsonResponse({ error: "D1 archive is not configured" }, 503);
  }

  const rawAfterId = url.searchParams.get("after_id");
  const afterId = rawAfterId === null ? 0 : Number.parseInt(rawAfterId, 10);
  if (!Number.isInteger(afterId) || afterId < 0) {
    return jsonResponse({ error: "Invalid after_id parameter" }, 400);
  }

  const rawLimit = url.searchParams.get("limit");
  const parsedLimit = rawLimit === null ? DEFAULT_EXPORT_LIMIT : Number.parseInt(rawLimit, 10);
  if (!Number.isInteger(parsedLimit) || parsedLimit < 1) {
    return jsonResponse({ error: "Invalid limit parameter" }, 400);
  }
  const limit = Math.min(parsedLimit, MAX_EXPORT_LIMIT);

  const sinceParam = url.searchParams.get("since");
  let sinceIso = null;
  if (sinceParam !== null && sinceParam.trim().length > 0) {
    sinceIso = normalizeTimestamp(sinceParam, null);
    if (sinceIso === null) {
      return jsonResponse({ error: "Invalid since timestamp" }, 400);
    }
  }

  const query =
    sinceIso !== null
      ? env.DB.prepare(
          `SELECT id, received_at, event_timestamp, event_name, distinct_id,
                  app_version, release_channel, os, arch, properties_json
           FROM telemetry_events
           WHERE id > ? AND event_timestamp >= ?
           ORDER BY id ASC
           LIMIT ?`,
        ).bind(afterId, sinceIso, limit + 1)
      : env.DB.prepare(
          `SELECT id, received_at, event_timestamp, event_name, distinct_id,
                  app_version, release_channel, os, arch, properties_json
           FROM telemetry_events
           WHERE id > ?
           ORDER BY id ASC
           LIMIT ?`,
        ).bind(afterId, limit + 1);

  const result = await query.all();
  const rows = Array.isArray(result?.results) ? result.results : [];
  const hasMore = rows.length > limit;
  const pageRows = hasMore ? rows.slice(0, limit) : rows;

  const lines = pageRows.map((row) => {
    let properties = {};
    try {
      properties = JSON.parse(row.properties_json);
    } catch {
      properties = {};
    }
    return JSON.stringify({
      id: row.id,
      received_at: row.received_at,
      timestamp: row.event_timestamp,
      event: row.event_name,
      distinct_id: row.distinct_id,
      app_version: row.app_version,
      release_channel: row.release_channel,
      os: row.os,
      arch: row.arch,
      properties,
    });
  });

  const headers = {
    "content-type": "application/x-ndjson; charset=utf-8",
    "cache-control": "no-store",
  };
  if (hasMore && pageRows.length > 0) {
    headers["x-next-cursor"] = String(pageRows[pageRows.length - 1].id);
  }

  return new Response(lines.length > 0 ? `${lines.join("\n")}\n` : "", {
    status: 200,
    headers,
  });
}

/** Creates a Cloudflare Worker fetch handler with injectable `fetch` and clock for testing. */
export function createTelemetryWorker({
  fetchImpl = globalThis.fetch,
  nowIso = () => new Date().toISOString(),
} = {}) {
  return {
    async fetch(request, env = {}) {
      const url = new URL(request.url);

      if (request.method === "GET" && url.pathname === "/health") {
        return jsonResponse({ ok: true });
      }

      if (request.method === "POST" && (url.pathname === "/batch" || url.pathname === "/batch/")) {
        return handleIngest(request, env, fetchImpl, nowIso);
      }

      if (request.method === "GET" && url.pathname === "/export") {
        return handleExport(request, env, url);
      }

      return jsonResponse({ error: "Not found" }, 404);
    },
  };
}

export default createTelemetryWorker();
