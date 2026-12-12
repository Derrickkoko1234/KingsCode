CREATE TABLE live_activity_registrations (
    id TEXT PRIMARY KEY NOT NULL,
    client_id TEXT NOT NULL REFERENCES auth_clients(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    activity_token TEXT NOT NULL,
    last_status TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (client_id, thread_id)
);

CREATE INDEX live_activity_registrations_thread ON live_activity_registrations(thread_id);

CREATE TRIGGER auth_client_live_activities_soft_revoke
AFTER UPDATE OF revoked_at_ms ON auth_clients
WHEN OLD.revoked_at_ms IS NULL AND NEW.revoked_at_ms IS NOT NULL
BEGIN
    DELETE FROM live_activity_registrations WHERE client_id = NEW.id;
END;
