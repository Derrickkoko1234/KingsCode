-- The exact rule (`{"toolKind","pattern"}` JSON) that "Always allow in project" stores for a
-- pending approval. NULL when no rule may safely cover the request.
ALTER TABLE pending_approvals ADD COLUMN rule_candidate_json TEXT;
