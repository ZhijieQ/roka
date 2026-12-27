-- no transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS audit_action ON roka.audit (action, id);
