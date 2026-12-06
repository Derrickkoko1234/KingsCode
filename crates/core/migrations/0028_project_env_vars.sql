-- Per-project environment variables (JSON object mapping KEY -> VALUE), injected into
-- terminals, worktree setup scripts, project actions, and agent sessions.
ALTER TABLE projects ADD COLUMN env_vars_json TEXT;
