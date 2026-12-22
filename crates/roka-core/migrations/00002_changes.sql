-- The transaction of each line: what became of records is read in the order it can be known. A transaction older than every one
-- still under way adds nothing more, so whoever reads up to there misses nothing.
ALTER TABLE roka.audit ADD COLUMN xid xid8 NOT NULL DEFAULT pg_current_xact_id();
CREATE INDEX audit_changes ON roka.audit (xid, id) WHERE op IS NOT NULL;
