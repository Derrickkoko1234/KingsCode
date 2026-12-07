-- Persisted daemon environment identity and remote-control auth tables.

CREATE TABLE environment_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    environment_id TEXT NOT NULL,
    label TEXT NOT NULL,
    machine_kind TEXT NOT NULL,             -- 'desktop' | 'server'
    exposure_mode TEXT NOT NULL DEFAULT 'local-only',
    bind_host TEXT NOT NULL DEFAULT '127.0.0.1',
    bind_port INTEGER NOT NULL DEFAULT 0,
    tailscale_serve_enabled INTEGER NOT NULL DEFAULT 0,
    allowed_origins_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE auth_pairing_tokens (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL,
    scopes_json TEXT NOT NULL,
    client_kind TEXT NOT NULL DEFAULT 'client',
    max_uses INTEGER NOT NULL DEFAULT 1,
    use_count INTEGER NOT NULL DEFAULT 0,
    expires_at_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE auth_clients (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    client_surface TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    scopes_json TEXT NOT NULL,
    peer_environment_id TEXT,
    mcp_access_json TEXT,
    created_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER,
    expires_at_ms INTEGER,
    revoked_at_ms INTEGER
);
