// Per-sender replay protection and rate limiting in a SQLite-backed Durable Object.

import { type DeliveryPayload, pushResponse } from "./contract.ts";
import { createProviderSender, type ProviderEnv, type ProviderOutcome } from "./providers.ts";

const RETENTION_MS = 10 * 60 * 1000;
const RATE_INTERVAL_MS = 1000;
const RATE_BURST = 60;
const providerSenders = new WeakMap<ProviderEnv, ReturnType<typeof createProviderSender>>();

interface Delivery {
  requestId: string;
  digest: string;
  payload: DeliveryPayload;
}

/** Private Durable Object keyed by the canonical, verified Ed25519 public key. */
export class PushSender {
  #storage: DurableObjectStorage;
  #inFlight = new Set<string>();
  #send: ReturnType<typeof createProviderSender>;

  constructor(state: DurableObjectState, env: ProviderEnv) {
    this.#storage = state.storage;
    let send = providerSenders.get(env);
    if (!send) {
      send = createProviderSender(env);
      providerSenders.set(env, send);
    }
    this.#send = send;
    this.#storage.sql.exec(`
      CREATE TABLE IF NOT EXISTS replay (
        request_id TEXT PRIMARY KEY, digest TEXT NOT NULL, expires_at INTEGER NOT NULL, outcome INTEGER
      );
      CREATE INDEX IF NOT EXISTS replay_expiry ON replay(expires_at);
      CREATE TABLE IF NOT EXISTS rate_limit (id INTEGER PRIMARY KEY, next_at INTEGER NOT NULL);
    `);
  }

  #admit(requestId: string, digest: string, now: number): ProviderOutcome | 409 | 429 | null {
    const { sql } = this.#storage;
    return this.#storage.transactionSync(() => {
      const record = sql
        .exec<{ digest: string; outcome: Exclude<ProviderOutcome, 503> | null }>(
          "SELECT digest, outcome FROM replay WHERE request_id = ? AND expires_at > ?",
          requestId,
          now,
        )
        .toArray()[0];
      if (record) {
        if (record.digest !== digest) return 409;
        sql.exec(
          "UPDATE replay SET expires_at = MAX(expires_at, ?) WHERE request_id = ?",
          now + RETENTION_MS,
          requestId,
        );
        if (record.outcome !== null) return record.outcome;
      }
      if (this.#inFlight.has(requestId)) return 503;
      const rate = sql
        .exec<{ next_at: number }>("SELECT next_at FROM rate_limit WHERE id = 1")
        .toArray()[0];
      // One timestamp implements a token bucket: replenish one send per second up to 60.
      const next = Math.max(now, rate?.next_at ?? now) + RATE_INTERVAL_MS;
      if (next > now + RATE_BURST * RATE_INTERVAL_MS) return 429;
      sql.exec("INSERT OR REPLACE INTO rate_limit (id, next_at) VALUES (1, ?)", next);
      if (!record) {
        sql.exec(
          "INSERT OR REPLACE INTO replay (request_id, digest, expires_at, outcome) VALUES (?, ?, ?, NULL)",
          requestId,
          digest,
          now + RETENTION_MS,
        );
      }
      return null;
    });
  }

  /** Claim a verified request before contacting the provider, or reuse its recorded outcome. */
  async fetch(request: Request): Promise<Response> {
    // Only the edge Worker has this binding. It sends a verified digest and parsed payload.
    const { requestId, digest, payload } = await request.json<Delivery>();
    // Set the first alarm before writing any replay data so a crash cannot orphan a record.
    if ((await this.#storage.getAlarm()) === null) {
      await this.#storage.setAlarm(Date.now() + RETENTION_MS);
    }
    const previous = this.#admit(requestId, digest, Date.now());
    if (previous !== null) return pushResponse(previous);
    this.#inFlight.add(requestId);
    try {
      // The output gate commits the digest and rate charge before external I/O. The in-memory
      // flag covers the live attempt, while a restarted instance can retry an unfinished record.
      const outcome = await this.#send(payload);
      if (outcome !== 503) {
        this.#storage.sql.exec(
          "UPDATE replay SET outcome = ? WHERE request_id = ?",
          outcome,
          requestId,
        );
      }
      return pushResponse(outcome);
    } finally {
      this.#inFlight.delete(requestId);
    }
  }

  /** Expire replay state even when this daemon makes no more requests. */
  async alarm(): Promise<void> {
    const now = Date.now();
    this.#storage.sql.exec("DELETE FROM replay WHERE expires_at <= ?", now);
    this.#storage.sql.exec("DELETE FROM rate_limit WHERE next_at <= ?", now);
    const { expires_at: next } = this.#storage.sql
      .exec<{ expires_at: number | null }>("SELECT MIN(expires_at) AS expires_at FROM replay")
      .one();
    if (next !== null) await this.#storage.setAlarm(next);
  }
}
