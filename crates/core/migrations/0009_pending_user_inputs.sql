CREATE TABLE IF NOT EXISTS pending_user_inputs (
    id                    TEXT PRIMARY KEY,
    thread_id             TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_id               TEXT REFERENCES turns(id) ON DELETE CASCADE,
    message               TEXT NOT NULL,
    requested_schema_json TEXT NOT NULL,
    status                TEXT NOT NULL,
    content_json          TEXT,
    created_at_ms         INTEGER NOT NULL,
    resolved_at_ms        INTEGER
);

CREATE INDEX IF NOT EXISTS idx_user_inputs_pending ON pending_user_inputs(thread_id, status);
