-- Denormalized summary columns on `threads` to eliminate per-row correlated subqueries
-- in thread listing and lookup queries (`select_threads!`).

ALTER TABLE threads ADD COLUMN latest_turn_id TEXT;
ALTER TABLE threads ADD COLUMN pending_approval_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE threads ADD COLUMN pending_user_input_count INTEGER NOT NULL DEFAULT 0;

-- Backfill existing threads from turns, pending_approvals, and pending_user_inputs.
UPDATE threads
SET latest_turn_id = (
        SELECT id
        FROM turns
        WHERE thread_id = threads.id
        ORDER BY turn_index DESC
        LIMIT 1
    ),
    pending_approval_count = (
        SELECT COUNT(*)
        FROM pending_approvals
        WHERE thread_id = threads.id
          AND status = 'pending'
    ),
    pending_user_input_count = (
        SELECT COUNT(*)
        FROM pending_user_inputs
        WHERE thread_id = threads.id
          AND status = 'pending'
    );

-- Keep `threads.latest_turn_id` in sync with `turns`.
CREATE TRIGGER IF NOT EXISTS trg_turns_after_insert_latest
AFTER INSERT ON turns
BEGIN
    UPDATE threads
    SET latest_turn_id = (
        SELECT id
        FROM turns
        WHERE thread_id = NEW.thread_id
        ORDER BY turn_index DESC
        LIMIT 1
    )
    WHERE id = NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_turns_after_update_latest
AFTER UPDATE OF id, turn_index, thread_id ON turns
BEGIN
    UPDATE threads
    SET latest_turn_id = (
        SELECT id
        FROM turns
        WHERE thread_id = NEW.thread_id
        ORDER BY turn_index DESC
        LIMIT 1
    )
    WHERE id = NEW.thread_id;
    UPDATE threads
    SET latest_turn_id = (
        SELECT id
        FROM turns
        WHERE thread_id = OLD.thread_id
        ORDER BY turn_index DESC
        LIMIT 1
    )
    WHERE id = OLD.thread_id
      AND OLD.thread_id != NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_turns_after_delete_latest
AFTER DELETE ON turns
BEGIN
    UPDATE threads
    SET latest_turn_id = (
        SELECT id
        FROM turns
        WHERE thread_id = OLD.thread_id
        ORDER BY turn_index DESC
        LIMIT 1
    )
    WHERE id = OLD.thread_id;
END;

-- Keep `threads.pending_approval_count` in sync with `pending_approvals`.
CREATE TRIGGER IF NOT EXISTS trg_pending_approvals_after_insert_count
AFTER INSERT ON pending_approvals
WHEN NEW.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_approval_count = (
        SELECT COUNT(*)
        FROM pending_approvals
        WHERE thread_id = NEW.thread_id
          AND status = 'pending'
    )
    WHERE id = NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_pending_approvals_after_update_count
AFTER UPDATE OF status, thread_id ON pending_approvals
WHEN OLD.status = 'pending' OR NEW.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_approval_count = (
        SELECT COUNT(*)
        FROM pending_approvals
        WHERE thread_id = NEW.thread_id
          AND status = 'pending'
    )
    WHERE id = NEW.thread_id;
    UPDATE threads
    SET pending_approval_count = (
        SELECT COUNT(*)
        FROM pending_approvals
        WHERE thread_id = OLD.thread_id
          AND status = 'pending'
    )
    WHERE id = OLD.thread_id
      AND OLD.thread_id != NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_pending_approvals_after_delete_count
AFTER DELETE ON pending_approvals
WHEN OLD.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_approval_count = (
        SELECT COUNT(*)
        FROM pending_approvals
        WHERE thread_id = OLD.thread_id
          AND status = 'pending'
    )
    WHERE id = OLD.thread_id;
END;

-- Keep `threads.pending_user_input_count` in sync with `pending_user_inputs`.
CREATE TRIGGER IF NOT EXISTS trg_pending_user_inputs_after_insert_count
AFTER INSERT ON pending_user_inputs
WHEN NEW.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_user_input_count = (
        SELECT COUNT(*)
        FROM pending_user_inputs
        WHERE thread_id = NEW.thread_id
          AND status = 'pending'
    )
    WHERE id = NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_pending_user_inputs_after_update_count
AFTER UPDATE OF status, thread_id ON pending_user_inputs
WHEN OLD.status = 'pending' OR NEW.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_user_input_count = (
        SELECT COUNT(*)
        FROM pending_user_inputs
        WHERE thread_id = NEW.thread_id
          AND status = 'pending'
    )
    WHERE id = NEW.thread_id;
    UPDATE threads
    SET pending_user_input_count = (
        SELECT COUNT(*)
        FROM pending_user_inputs
        WHERE thread_id = OLD.thread_id
          AND status = 'pending'
    )
    WHERE id = OLD.thread_id
      AND OLD.thread_id != NEW.thread_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_pending_user_inputs_after_delete_count
AFTER DELETE ON pending_user_inputs
WHEN OLD.status = 'pending'
BEGIN
    UPDATE threads
    SET pending_user_input_count = (
        SELECT COUNT(*)
        FROM pending_user_inputs
        WHERE thread_id = OLD.thread_id
          AND status = 'pending'
    )
    WHERE id = OLD.thread_id;
END;
