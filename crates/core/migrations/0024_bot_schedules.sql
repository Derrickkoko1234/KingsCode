-- Scheduled tasks that wake a bot instead of prompting a project thread.
ALTER TABLE scheduled_tasks ADD COLUMN bot_id TEXT REFERENCES bots(id) ON DELETE CASCADE;
ALTER TABLE scheduled_tasks ADD COLUMN bot_runs_in TEXT;
ALTER TABLE scheduled_tasks ADD COLUMN bot_results_to TEXT;
CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_bot ON scheduled_tasks(bot_id);
