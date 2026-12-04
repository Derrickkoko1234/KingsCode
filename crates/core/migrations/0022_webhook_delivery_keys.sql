-- Webhook intake: the rendered replay and coalesce keys of each delivery, so a repeated request
-- is recognised (`duplicate`) and a burst is folded into one run (`coalesced`).
ALTER TABLE scheduled_task_webhook_deliveries ADD COLUMN replay_key TEXT;
ALTER TABLE scheduled_task_webhook_deliveries ADD COLUMN coalesce_key TEXT;

CREATE INDEX IF NOT EXISTS idx_scheduled_task_deliveries_replay
    ON scheduled_task_webhook_deliveries(task_id, replay_key);
CREATE INDEX IF NOT EXISTS idx_scheduled_task_deliveries_coalesce
    ON scheduled_task_webhook_deliveries(task_id, coalesce_key, received_at_ms);
