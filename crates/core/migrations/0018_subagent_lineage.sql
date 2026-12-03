-- Persisted parent linkage and delegation metadata for app-owned subagent child threads.
ALTER TABLE threads ADD COLUMN parent_thread_id TEXT;
ALTER TABLE threads ADD COLUMN relationship_to_parent TEXT;
ALTER TABLE threads ADD COLUMN delegated_task_id TEXT;
ALTER TABLE threads ADD COLUMN delegated_by_turn_id TEXT;
ALTER TABLE threads ADD COLUMN delegated_prompt TEXT;
ALTER TABLE threads ADD COLUMN delegated_role TEXT;
ALTER TABLE threads ADD COLUMN delegated_result_summary TEXT;
ALTER TABLE threads ADD COLUMN delegated_completion_delivered INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_threads_parent_thread_id
    ON threads(parent_thread_id)
    WHERE parent_thread_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_threads_delegated_task_id
    ON threads(delegated_task_id)
    WHERE delegated_task_id IS NOT NULL;
