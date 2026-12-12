CREATE TABLE push_token_registrations (
    id TEXT PRIMARY KEY NOT NULL,
    client_id TEXT NOT NULL REFERENCES auth_clients(id) ON DELETE CASCADE,
    platform TEXT NOT NULL CHECK (platform IN ('apns', 'fcm')),
    token TEXT NOT NULL,
    label TEXT,
    generation INTEGER NOT NULL DEFAULT 1 CHECK (generation > 0),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (client_id, platform)
);

-- Auth clients use soft revocation, so remove registrations when a session is revoked.
CREATE TRIGGER auth_client_push_tokens_soft_revoke
AFTER UPDATE OF revoked_at_ms ON auth_clients
WHEN OLD.revoked_at_ms IS NULL AND NEW.revoked_at_ms IS NOT NULL
BEGIN
    DELETE FROM push_token_registrations WHERE client_id = NEW.id;
END;
