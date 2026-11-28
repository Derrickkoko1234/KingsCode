CREATE TABLE IF NOT EXISTS blobs (
    id              TEXT PRIMARY KEY,
    thread_id       TEXT REFERENCES threads(id) ON DELETE SET NULL,
    kind            TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,
    storage_relpath TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_blobs_thread ON blobs(thread_id);
