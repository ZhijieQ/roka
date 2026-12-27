-- One who is made up: he came with the data a system for trying is filled with, and nobody signs in as him.
ALTER TABLE roka_accounts.account
  ADD COLUMN made_up boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT account_made_up CHECK (NOT made_up OR (kind = 'person' AND password IS NULL));

ALTER TABLE roka_accounts.session
  DROP CONSTRAINT session_as_guest,
  DROP COLUMN as_guest,
  ADD COLUMN seat uuid REFERENCES roka_accounts.account,
  ADD CONSTRAINT session_seat CHECK (seat IS NULL OR (kind IN ('browser', 'device') AND looks_as IS NULL));
CREATE INDEX session_seat ON roka_accounts.session (seat) WHERE seat IS NOT NULL;

DROP TABLE roka_accounts.pair;
