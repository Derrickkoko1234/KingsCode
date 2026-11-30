-- How the user files a thread in the sidebar: pinned (and its order among pins), settled or kept
-- active, its position in the Active list, snoozed until a time, and whether it may auto-settle.
-- Timestamps are epoch milliseconds; NULL means "not set".
ALTER TABLE threads ADD COLUMN pinned_at_ms INTEGER;
ALTER TABLE threads ADD COLUMN pin_order_key TEXT;
ALTER TABLE threads ADD COLUMN active_order_key TEXT;
ALTER TABLE threads ADD COLUMN settled_override TEXT;
ALTER TABLE threads ADD COLUMN settled_at_ms INTEGER;
ALTER TABLE threads ADD COLUMN unsettled_at_ms INTEGER;
ALTER TABLE threads ADD COLUMN snoozed_until_ms INTEGER;
ALTER TABLE threads ADD COLUMN snoozed_at_ms INTEGER;
ALTER TABLE threads ADD COLUMN auto_settle_disabled_at_ms INTEGER;
