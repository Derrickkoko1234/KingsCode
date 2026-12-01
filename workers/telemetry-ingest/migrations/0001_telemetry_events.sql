-- Permanent archive of sanitized anonymous KingsCode telemetry events.
-- Never stores prompts, code, file paths, repository names, IPs, or raw errors.
CREATE TABLE IF NOT EXISTS telemetry_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  received_at TEXT NOT NULL,
  event_timestamp TEXT NOT NULL,
  event_name TEXT NOT NULL,
  distinct_id TEXT NOT NULL,
  app_version TEXT,
  release_channel TEXT,
  os TEXT,
  arch TEXT,
  properties_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_telemetry_events_time
  ON telemetry_events (event_timestamp);

CREATE INDEX IF NOT EXISTS idx_telemetry_events_name_time
  ON telemetry_events (event_name, event_timestamp);

CREATE INDEX IF NOT EXISTS idx_telemetry_events_distinct
  ON telemetry_events (distinct_id);
