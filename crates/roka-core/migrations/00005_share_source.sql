-- Who gave a share: a person by hand (the routes of roka-permissions), or the system as part of what it does (tx.share). Each
-- takes back its own, and neither takes the other's place. What was shared before is taken as given by hand.
ALTER TABLE roka.share ADD COLUMN source text NOT NULL DEFAULT 'person' CHECK (source IN ('person', 'system'));
ALTER TABLE roka.share DROP CONSTRAINT share_pkey;
ALTER TABLE roka.share ADD PRIMARY KEY (account_id, kind, record_id, source);
