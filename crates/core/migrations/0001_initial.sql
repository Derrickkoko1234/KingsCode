CREATE TABLE IF NOT EXISTS projects (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    root_path       TEXT NOT NULL UNIQUE,
    default_branch  TEXT NOT NULL,
    setup_script    TEXT,
    created_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS threads (
    id                  TEXT PRIMARY KEY,
    project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title               TEXT NOT NULL,
    provider            TEXT NOT NULL,
    provider_agent_id   TEXT NOT NULL,
    model               TEXT,
    provider_session_id TEXT,
    workspace_mode      TEXT NOT NULL,
    branch              TEXT,
    base_ref            TEXT,
    worktree_path       TEXT,
    status              TEXT NOT NULL,
    archived            INTEGER NOT NULL DEFAULT 0,
    last_seq            INTEGER NOT NULL DEFAULT 0,
    created_at_ms       INTEGER NOT NULL,
    updated_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS turns (
    id                    TEXT PRIMARY KEY,
    thread_id             TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_index            INTEGER NOT NULL,
    status                TEXT NOT NULL,
    head_sha              TEXT,
    pre_turn_commit_sha   TEXT,
    pre_turn_index_sha    TEXT,
    pre_turn_ref          TEXT,
    post_turn_commit_sha  TEXT,
    post_turn_ref         TEXT,
    input_tokens          INTEGER,
    output_tokens         INTEGER,
    context_used_tokens   INTEGER,
    context_window_tokens INTEGER,
    cost_usd              REAL,
    started_at_ms         INTEGER NOT NULL,
    finished_at_ms        INTEGER,
    UNIQUE(thread_id, turn_index)
);

CREATE TABLE IF NOT EXISTS thread_events (
    thread_id       TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL,
    turn_id         TEXT REFERENCES turns(id) ON DELETE SET NULL,
    kind            TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    PRIMARY KEY (thread_id, seq)
);

CREATE TABLE IF NOT EXISTS queued_messages (
    id               TEXT PRIMARY KEY,
    thread_id        TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    position         INTEGER NOT NULL,
    prompt_text      TEXT NOT NULL,
    attachments_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_approvals (
    id              TEXT PRIMARY KEY,
    thread_id       TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_id         TEXT REFERENCES turns(id) ON DELETE CASCADE,
    tool_name       TEXT NOT NULL,
    summary         TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    status          TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    resolved_at_ms  INTEGER
);

CREATE TABLE IF NOT EXISTS approval_rules (
    id                TEXT PRIMARY KEY,
    project_id        TEXT REFERENCES projects(id) ON DELETE CASCADE,
    provider_agent_id TEXT NOT NULL,
    tool_kind         TEXT NOT NULL,
    pattern           TEXT NOT NULL,
    decision          TEXT NOT NULL,
    created_at_ms     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS processes (
    id                 TEXT PRIMARY KEY,
    thread_id          TEXT REFERENCES threads(id) ON DELETE SET NULL,
    kind               TEXT NOT NULL,
    pgid               INTEGER NOT NULL,
    leader_pid         INTEGER NOT NULL,
    leader_start_time  INTEGER NOT NULL,
    started_at_ms      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value_json      TEXT NOT NULL,
    updated_at_ms   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_threads_project_updated ON threads(project_id, archived, updated_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_turns_thread ON turns(thread_id, turn_index);
CREATE INDEX IF NOT EXISTS idx_approvals_pending ON pending_approvals(thread_id, status);
CREATE UNIQUE INDEX IF NOT EXISTS idx_approval_rules_project
    ON approval_rules(project_id, provider_agent_id, tool_kind, pattern)
    WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_approval_rules_global
    ON approval_rules(provider_agent_id, tool_kind, pattern)
    WHERE project_id IS NULL;
