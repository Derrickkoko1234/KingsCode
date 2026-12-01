-- The agent a queued message is for when it differs from the thread's: starting it hands the
-- thread to that agent.
ALTER TABLE queued_messages ADD COLUMN provider_agent_id TEXT;
