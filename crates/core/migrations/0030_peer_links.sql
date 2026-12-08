CREATE TABLE peer_links (
    environment_id TEXT PRIMARY KEY NOT NULL,
    label TEXT NOT NULL,
    urls_json TEXT NOT NULL,
    access_json TEXT NOT NULL,
    bearer_token TEXT NOT NULL,
    issuer_session_id TEXT NOT NULL,
    linked_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    last_reached_at_ms INTEGER,
    last_error TEXT
);

ALTER TABLE auth_pairing_tokens ADD COLUMN peer_access_json TEXT;

ALTER TABLE threads ADD COLUMN peer_client_id TEXT;
ALTER TABLE threads ADD COLUMN peer_runtime_ceiling TEXT;
ALTER TABLE threads ADD COLUMN peer_worktree_only INTEGER NOT NULL DEFAULT 0
    CHECK (peer_worktree_only IN (0, 1));

CREATE TABLE peer_link_requests (
    request_id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_id TEXT,
    status TEXT NOT NULL CHECK (
        status IN ('pending', 'answering', 'linked', 'declined', 'failed')
    )
);

CREATE INDEX peer_link_requests_thread_id_idx ON peer_link_requests(thread_id);
