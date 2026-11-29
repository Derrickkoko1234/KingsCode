ALTER TABLE projects ADD COLUMN trust_claude_settings INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS idx_thread_events_kind_thread_seq ON thread_events(kind, thread_id, seq);
