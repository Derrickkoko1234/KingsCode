ALTER TABLE environment_meta ADD COLUMN peer_identity_pkcs8 BLOB;
ALTER TABLE peer_links ADD COLUMN peer_public_key TEXT;
