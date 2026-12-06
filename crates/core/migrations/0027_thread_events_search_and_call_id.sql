-- FTS5 trigram index for message search (`user_message` and `message_completed`),
-- extracted `call_id` virtual column + index for `read_tool_output`, and child index
-- for `bot_item_events`.

-- Stable `INTEGER PRIMARY KEY` mapping so `VACUUM` / `VACUUM INTO` never invalidates FTS5 rowids
-- (whereas `thread_events` has a composite `(thread_id, seq)` primary key whose implicit rowid can
-- be reassigned by `VACUUM`).
CREATE TABLE IF NOT EXISTS thread_message_fts_map (
    id        INTEGER PRIMARY KEY,
    thread_id TEXT NOT NULL,
    seq       INTEGER NOT NULL,
    UNIQUE (thread_id, seq)
);

-- Contentless FTS5 index with trigram tokenizer (case-insensitive substring matching without
-- duplicating message text). `contentless_delete = 1` enables O(log n) deletions by rowid.
CREATE VIRTUAL TABLE IF NOT EXISTS thread_events_fts USING fts5(
    text,
    content = '',
    contentless_delete = 1,
    tokenize = 'trigram'
);

-- Backfill existing chat messages into the FTS5 index.
INSERT INTO thread_message_fts_map (thread_id, seq)
SELECT thread_id, seq
FROM thread_events
WHERE kind IN ('user_message', 'message_completed')
  AND json_type(payload_json, '$.text') = 'text'
  AND length(trim(json_extract(payload_json, '$.text'))) > 0;

INSERT INTO thread_events_fts (rowid, text)
SELECT m.id, json_extract(te.payload_json, '$.text')
FROM thread_message_fts_map AS m
JOIN thread_events AS te
  ON te.thread_id = m.thread_id
 AND te.seq = m.seq;

CREATE TRIGGER IF NOT EXISTS trg_thread_events_fts_insert
AFTER INSERT ON thread_events
WHEN NEW.kind IN ('user_message', 'message_completed')
 AND json_type(NEW.payload_json, '$.text') = 'text'
 AND length(trim(json_extract(NEW.payload_json, '$.text'))) > 0
BEGIN
    INSERT INTO thread_message_fts_map (thread_id, seq)
    VALUES (NEW.thread_id, NEW.seq);
    INSERT INTO thread_events_fts (rowid, text)
    VALUES (last_insert_rowid(), json_extract(NEW.payload_json, '$.text'));
END;

CREATE TRIGGER IF NOT EXISTS trg_thread_events_fts_delete
AFTER DELETE ON thread_events
WHEN OLD.kind IN ('user_message', 'message_completed')
BEGIN
    DELETE FROM thread_events_fts
    WHERE rowid = (
        SELECT id
        FROM thread_message_fts_map
        WHERE thread_id = OLD.thread_id
          AND seq = OLD.seq
    );
    DELETE FROM thread_message_fts_map
    WHERE thread_id = OLD.thread_id
      AND seq = OLD.seq;
END;

CREATE TRIGGER IF NOT EXISTS trg_thread_events_fts_update
AFTER UPDATE OF thread_id, seq, kind, payload_json ON thread_events
WHEN OLD.kind IN ('user_message', 'message_completed')
  OR NEW.kind IN ('user_message', 'message_completed')
BEGIN
    DELETE FROM thread_events_fts
    WHERE rowid = (
        SELECT id
        FROM thread_message_fts_map
        WHERE thread_id = OLD.thread_id
          AND seq = OLD.seq
    );
    DELETE FROM thread_message_fts_map
    WHERE thread_id = OLD.thread_id
      AND seq = OLD.seq;
    INSERT INTO thread_message_fts_map (thread_id, seq)
    SELECT NEW.thread_id, NEW.seq
    WHERE NEW.kind IN ('user_message', 'message_completed')
      AND json_type(NEW.payload_json, '$.text') = 'text'
      AND length(trim(json_extract(NEW.payload_json, '$.text'))) > 0;
    INSERT INTO thread_events_fts (rowid, text)
    SELECT m.id, json_extract(NEW.payload_json, '$.text')
    FROM thread_message_fts_map AS m
    WHERE m.thread_id = NEW.thread_id
      AND m.seq = NEW.seq
      AND NEW.kind IN ('user_message', 'message_completed')
      AND json_type(NEW.payload_json, '$.text') = 'text'
      AND length(trim(json_extract(NEW.payload_json, '$.text'))) > 0;
END;

-- Partial index for the <3-char fallback query path in `search_thread_messages`,
-- avoiding scans over non-message events (tool calls, diffs, status updates).
CREATE INDEX IF NOT EXISTS idx_thread_events_messages_recent
    ON thread_events(created_at_ms DESC, seq DESC)
    WHERE kind IN ('user_message', 'message_completed');

-- Generated virtual `call_id` column and partial index so `read_tool_output` fetches only
-- events for the requested tool call instead of all tool events on the thread.
ALTER TABLE thread_events ADD COLUMN call_id TEXT
    GENERATED ALWAYS AS (
        CASE
            WHEN kind IN ('tool_call_started', 'tool_call_updated', 'tool_call_finished')
            THEN json_extract(payload_json, '$.call_id')
            ELSE NULL
        END
    ) VIRTUAL;

CREATE INDEX IF NOT EXISTS idx_thread_events_thread_call_id
    ON thread_events(thread_id, call_id, seq)
    WHERE call_id IS NOT NULL;

-- Index `bot_item_events(item_id, created_at_ms DESC)` for item event queries, cascade deletes,
-- and history retention pruning.
CREATE INDEX IF NOT EXISTS idx_bot_item_events_item_created
    ON bot_item_events(item_id, created_at_ms DESC);
