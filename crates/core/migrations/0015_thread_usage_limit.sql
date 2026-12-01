-- A turn stopped by an agent usage limit: the failed turn, when the limit resets (epoch ms, NULL
-- when unknown), and what the user chose to do about it. `usage_limit_turn_id` is NULL while the
-- thread is not limited; a new turn clears the state.
ALTER TABLE threads ADD COLUMN usage_limit_turn_id TEXT;
ALTER TABLE threads ADD COLUMN usage_limit_reset_at_ms INTEGER;
-- 1 resumes at the reset, 0 does not, NULL leaves it to the global setting.
ALTER TABLE threads ADD COLUMN limit_auto_resume INTEGER;
ALTER TABLE threads ADD COLUMN limit_snooze INTEGER NOT NULL DEFAULT 0;
-- Automatic resumes in a row that ended in a limit again. `limit_resume_pending` marks the resume
-- in flight so its new turn keeps this chain; any other new turn starts a fresh one.
ALTER TABLE threads ADD COLUMN limit_resume_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE threads ADD COLUMN limit_resume_pending INTEGER NOT NULL DEFAULT 0;
