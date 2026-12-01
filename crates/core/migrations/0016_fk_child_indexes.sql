-- Index foreign-key child columns referenced with ON DELETE SET NULL or ON DELETE CASCADE so
-- deleting turns or threads with foreign_keys=ON does not full-scan child tables on the single
-- SQLite writer connection.
CREATE INDEX IF NOT EXISTS idx_thread_events_turn_id ON thread_events(turn_id);
CREATE INDEX IF NOT EXISTS idx_pending_approvals_turn_id ON pending_approvals(turn_id);
CREATE INDEX IF NOT EXISTS idx_pending_user_inputs_turn_id ON pending_user_inputs(turn_id);
CREATE INDEX IF NOT EXISTS idx_processes_thread_id ON processes(thread_id);
