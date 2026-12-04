-- Manual ("run now") runs have no occurrence of their own: they record the wall-clock start in
-- `scheduled_for_ms` and are kept apart from the occurrence index, so back-to-back manual runs
-- (or one that lands on the same millisecond as a scheduled occurrence) never collide.
-- Overlap between runs is prevented by the claim itself, not by this index.
ALTER TABLE scheduled_task_runs ADD COLUMN manual INTEGER NOT NULL DEFAULT 0;

DROP INDEX IF EXISTS idx_scheduled_task_runs_occurrence;
CREATE UNIQUE INDEX IF NOT EXISTS idx_scheduled_task_runs_occurrence
    ON scheduled_task_runs(task_id, scheduled_for_ms) WHERE manual = 0;
