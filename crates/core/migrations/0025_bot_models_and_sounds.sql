-- Backup models a bot switches to when its main model hits a usage limit, and which model each
-- run ended up on. `{}` reads as no backups, waiting for the reset when every model is limited.
ALTER TABLE bots ADD COLUMN fallback_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE bot_runs ADD COLUMN agent_id TEXT;
ALTER TABLE bot_runs ADD COLUMN model TEXT;
ALTER TABLE bot_runs ADD COLUMN used_backup INTEGER NOT NULL DEFAULT 0;

-- The sound a notification plays when it arrives, chosen by the bot that sent it; NULL is silent.
ALTER TABLE notifications ADD COLUMN sound TEXT;
-- Bot sounds had no setting until now, so every stored "off" is the old default: turn them on.
UPDATE bots SET notification_json = json_set(notification_json, '$.sound', json('true'));
