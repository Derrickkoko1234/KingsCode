-- Bots: named long-lived helpers with their own instructions, memory, chats, and runs.
-- Notifications are the inbox bots and automations write to.

CREATE TABLE IF NOT EXISTS bots (
    id                TEXT PRIMARY KEY,
    slug              TEXT NOT NULL UNIQUE,
    name              TEXT NOT NULL,
    purpose           TEXT NOT NULL DEFAULT '',
    avatar_json       TEXT,
    template_id       TEXT,
    project_ids_json  TEXT NOT NULL DEFAULT '[]',   -- [] = global
    agent_id          TEXT NOT NULL,
    model_selection_json TEXT NOT NULL,
    runtime_mode      TEXT NOT NULL,
    tools_json        TEXT NOT NULL,
    notification_json TEXT NOT NULL,
    limits_json       TEXT NOT NULL,
    home_thread_id    TEXT REFERENCES threads(id) ON DELETE SET NULL,
    first_run         INTEGER NOT NULL DEFAULT 1,
    paused            INTEGER NOT NULL DEFAULT 0,
    disabled_reason   TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    sidebar_order     INTEGER,
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL
);

-- A thread a bot owns is a bot chat: it belongs to the bot's page, not a project list.
ALTER TABLE threads ADD COLUMN bot_id TEXT REFERENCES bots(id) ON DELETE SET NULL;
-- Hidden text prepended once to the agent prompt of the thread's next turn (bot preamble).
ALTER TABLE threads ADD COLUMN pending_preamble TEXT;
CREATE INDEX IF NOT EXISTS idx_threads_bot ON threads(bot_id);

-- A bot-owned automation goes away with its bot instead of outliving it.
ALTER TABLE automations ADD COLUMN bot_id TEXT REFERENCES bots(id) ON DELETE CASCADE;

CREATE TABLE IF NOT EXISTS bot_runs (
    id                TEXT PRIMARY KEY,
    bot_id            TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    automation_id     TEXT,
    automation_run_id TEXT,
    thread_id         TEXT,
    subject           TEXT,
    status            TEXT NOT NULL,        -- queued | running | waiting | done | quiet | failed | cancelled
    summary           TEXT,
    error             TEXT,
    started_at_ms     INTEGER NOT NULL,
    finished_at_ms    INTEGER
);
CREATE INDEX IF NOT EXISTS idx_bot_runs_bot ON bot_runs(bot_id, started_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_items (
    id             TEXT PRIMARY KEY,
    bot_id         TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    number         INTEGER NOT NULL,
    title          TEXT NOT NULL,
    done_means     TEXT,
    status         TEXT NOT NULL,        -- planned | working | waiting | needs_you | done | canceled
    question_json  TEXT,
    links_json     TEXT NOT NULL DEFAULT '[]',
    version        INTEGER NOT NULL DEFAULT 1,
    created_at_ms  INTEGER NOT NULL,
    updated_at_ms  INTEGER NOT NULL,
    UNIQUE (bot_id, number)
);

CREATE TABLE IF NOT EXISTS bot_item_events (
    id            TEXT PRIMARY KEY,
    item_id       TEXT NOT NULL REFERENCES bot_items(id) ON DELETE CASCADE,
    actor         TEXT NOT NULL,         -- bot | user
    kind          TEXT NOT NULL,         -- comment | status | answer | link
    body          TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS notifications (
    id            TEXT PRIMARY KEY,
    source_kind   TEXT NOT NULL,   -- bot | automation | system
    source_id     TEXT,
    level         TEXT NOT NULL,   -- info | success | attention | error
    title         TEXT NOT NULL,
    body          TEXT,
    actions_json  TEXT NOT NULL DEFAULT '[]',
    read_at_ms    INTEGER,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notifications_recent ON notifications(created_at_ms DESC);
