-- A forked thread remembers the thread (and turn) it was forked from, for its lineage.
ALTER TABLE threads ADD COLUMN forked_from_thread_id TEXT;
ALTER TABLE threads ADD COLUMN forked_from_turn_id TEXT;
