-- no transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS session_client ON roka_accounts.session (client_id, account_id) WHERE client_id IS NOT NULL;
