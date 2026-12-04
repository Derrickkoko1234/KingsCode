-- Scheduled tasks, automations, and durable workflow runs.

CREATE TABLE IF NOT EXISTS scheduled_tasks (
    id                  TEXT PRIMARY KEY,
    project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title               TEXT NOT NULL,
    prompt              TEXT NOT NULL,
    enabled             INTEGER NOT NULL DEFAULT 1,
    schedule_kind       TEXT NOT NULL,
    schedule_json       TEXT NOT NULL,
    thread_id           TEXT REFERENCES threads(id) ON DELETE SET NULL,
    thread_mode         TEXT NOT NULL,
    model_selection_json TEXT NOT NULL,
    runtime_mode        TEXT NOT NULL,
    interaction_mode    TEXT NOT NULL,
    created_by          TEXT NOT NULL,
    creation_source     TEXT NOT NULL,
    next_run_at_ms      INTEGER,
    last_run_at_ms      INTEGER,
    last_run_status     TEXT NOT NULL DEFAULT 'never',
    last_run_error      TEXT,
    run_count           INTEGER NOT NULL DEFAULT 0,
    webhook_token_hash  TEXT,
    webhook_path        TEXT,
    webhook_secret      TEXT,
    signature_header    TEXT,
    signature_prefix    TEXT,
    signature_encoding  TEXT,
    created_at_ms       INTEGER NOT NULL,
    updated_at_ms       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_due
    ON scheduled_tasks(enabled, next_run_at_ms);

-- One row per occurrence. The unique index makes a run idempotent: inserting it and moving
-- `next_run_at_ms` happen in one transaction, so a crash can neither double-run nor lose one.
CREATE TABLE IF NOT EXISTS scheduled_task_runs (
    id               TEXT PRIMARY KEY,
    task_id          TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    thread_id        TEXT,
    scheduled_for_ms INTEGER NOT NULL,
    started_at_ms    INTEGER,
    finished_at_ms   INTEGER,
    status           TEXT NOT NULL,
    error            TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_scheduled_task_runs_occurrence
    ON scheduled_task_runs(task_id, scheduled_for_ms);

CREATE TABLE IF NOT EXISTS scheduled_task_webhook_deliveries (
    id                 TEXT PRIMARY KEY,
    task_id            TEXT NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
    received_at_ms     INTEGER NOT NULL,
    method             TEXT NOT NULL,
    content_type       TEXT,
    body_bytes         INTEGER NOT NULL,
    outcome            TEXT NOT NULL,
    signature_verified INTEGER NOT NULL,
    missing_fields_json TEXT NOT NULL DEFAULT '[]',
    error              TEXT,
    query              TEXT NOT NULL DEFAULT '',
    headers_json       TEXT NOT NULL DEFAULT '{}',
    body               TEXT NOT NULL DEFAULT '',
    body_truncated     INTEGER NOT NULL DEFAULT 0,
    rendered_prompt    TEXT
);
CREATE INDEX IF NOT EXISTS idx_scheduled_task_deliveries_task
    ON scheduled_task_webhook_deliveries(task_id, received_at_ms DESC);

CREATE TABLE IF NOT EXISTS automations (
    id                    TEXT PRIMARY KEY,
    project_id            TEXT REFERENCES projects(id) ON DELETE CASCADE,
    name                  TEXT NOT NULL,
    enabled               INTEGER NOT NULL DEFAULT 1,
    trigger_kind          TEXT NOT NULL,
    trigger_json          TEXT NOT NULL,
    conditions_json       TEXT NOT NULL DEFAULT '[]',
    actions_json          TEXT NOT NULL,
    max_iterations        INTEGER,
    consecutive_failures  INTEGER NOT NULL DEFAULT 0,
    disabled_reason       TEXT,
    run_count             INTEGER NOT NULL DEFAULT 0,
    created_at_ms         INTEGER NOT NULL,
    updated_at_ms         INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS automation_runs (
    id                TEXT PRIMARY KEY,
    automation_id     TEXT NOT NULL REFERENCES automations(id) ON DELETE CASCADE,
    idempotency_key   TEXT NOT NULL,
    trigger_event_json TEXT NOT NULL,
    status            TEXT NOT NULL,
    detail            TEXT,
    started_at_ms     INTEGER NOT NULL,
    finished_at_ms    INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_automation_runs_event
    ON automation_runs(automation_id, idempotency_key);
CREATE INDEX IF NOT EXISTS idx_automation_runs_recent
    ON automation_runs(automation_id, started_at_ms DESC);

-- Threads an automation started, so it never triggers on its own work.
CREATE TABLE IF NOT EXISTS automation_threads (
    automation_id TEXT NOT NULL REFERENCES automations(id) ON DELETE CASCADE,
    thread_id     TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (automation_id, thread_id)
);

-- A workflow run's state machine. `state_json` holds the definition, variables, and the
-- cursor, so a run resumes exactly where it stopped after a restart.
CREATE TABLE IF NOT EXISTS workflow_runs (
    id              TEXT PRIMARY KEY,
    workflow        TEXT NOT NULL,
    version         INTEGER NOT NULL,
    title           TEXT NOT NULL,
    status          TEXT NOT NULL,
    detail          TEXT,
    result_json     TEXT,
    pauses          INTEGER NOT NULL DEFAULT 0,
    resumes_at_ms   INTEGER,
    parent_run_id   TEXT,
    parent_step     TEXT,
    tags_json       TEXT,
    subject_json    TEXT,
    state_json      TEXT NOT NULL,
    started_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER
);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_recent ON workflow_runs(started_at_ms DESC);

CREATE TABLE IF NOT EXISTS workflow_run_steps (
    run_id       TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    status       TEXT NOT NULL,
    attempts     INTEGER NOT NULL DEFAULT 1,
    detail       TEXT,
    thread_id    TEXT,
    result_json  TEXT,
    said         TEXT,
    started_at_ms INTEGER NOT NULL,
    ended_at_ms  INTEGER,
    PRIMARY KEY (run_id, position)
);

CREATE TABLE IF NOT EXISTS workflow_questions (
    run_id      TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    request_json TEXT NOT NULL,
    kind        TEXT,
    thread_id   TEXT,
    asked_at_ms INTEGER NOT NULL,
    answer_json TEXT,
    answered_at_ms INTEGER,
    PRIMARY KEY (run_id, name)
);
