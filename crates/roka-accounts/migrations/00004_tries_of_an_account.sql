-- no transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS attempt_account ON roka_accounts.attempt (account_id, at);
