-- Shares whose time is over are looked for and go.
CREATE INDEX share_until ON roka.share (until) WHERE until IS NOT NULL;
