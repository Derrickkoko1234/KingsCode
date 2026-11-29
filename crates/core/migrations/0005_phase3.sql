-- Turn checkpoint capture state and the files each turn changed (JSON array of
-- `CheckpointFileSummary`).
ALTER TABLE turns ADD COLUMN checkpoint_status TEXT;
ALTER TABLE turns ADD COLUMN checkpoint_warning TEXT;
ALTER TABLE turns ADD COLUMN checkpoint_files_json TEXT;

-- Set by a rollback and consumed by the next turn: a note for the agent and whether to fork
-- the provider session.
ALTER TABLE threads ADD COLUMN pending_rollback_note TEXT;
ALTER TABLE threads ADD COLUMN pending_fork_session INTEGER NOT NULL DEFAULT 0;

-- The agent-facing prompt and structured client context (for example inline diff comments)
-- of a queued message.
ALTER TABLE queued_messages ADD COLUMN provider_text TEXT;
ALTER TABLE queued_messages ADD COLUMN context_json TEXT;
