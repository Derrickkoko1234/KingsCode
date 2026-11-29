-- What a queued message needs to start its turn exactly as if it had been sent directly.
ALTER TABLE queued_messages ADD COLUMN message_id TEXT;
ALTER TABLE queued_messages ADD COLUMN model TEXT;
ALTER TABLE queued_messages ADD COLUMN config_values_json TEXT NOT NULL DEFAULT '[]';
CREATE INDEX IF NOT EXISTS idx_queued_messages_thread ON queued_messages(thread_id, position);
