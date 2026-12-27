-- no transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS audit_acting ON roka.audit (acting_id, id) WHERE acting_id IS NOT NULL;
