-- Where a scheduled task's new threads run: the UI's workspace strategy
-- (`{"type":"root"}`, `{"type":"worktree",...}`, or `{"type":"existing_worktree",...}`).
ALTER TABLE scheduled_tasks
    ADD COLUMN workspace_strategy_json TEXT NOT NULL DEFAULT '{"type":"root"}';
