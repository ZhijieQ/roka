-- no transaction
-- What waits for somebody leaves out what he did an earlier step of: his own steps are looked up, not everybody's read through.
CREATE INDEX CONCURRENTLY IF NOT EXISTS step_by_whom ON roka.step (account_id, kind, step) INCLUDE (record_id);
