-- no transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS session_parent ON roka_accounts.session (parent_id) WHERE parent_id IS NOT NULL;
