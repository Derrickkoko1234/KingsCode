-- A side chat: a fork opened beside its source thread, shown inside the source's view rather
-- than in thread lists.
ALTER TABLE threads ADD COLUMN side_chat INTEGER NOT NULL DEFAULT 0;
