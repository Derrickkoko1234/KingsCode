-- The ACP session options (such as reasoning effort) the thread's latest turn asked for, as a JSON
-- array of `AgentConfigValue`, so clients can show what a thread runs with.
ALTER TABLE threads ADD COLUMN config_values_json TEXT;
