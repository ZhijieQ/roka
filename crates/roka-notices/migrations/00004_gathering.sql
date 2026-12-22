-- One sort of notice to one person on one way out that waits to go together, until it goes: one at most, so that what is held is
-- sure to have one that sends it.
CREATE TABLE roka_notices.gathering (
  account_id uuid NOT NULL,
  kind       text NOT NULL,
  channel    text NOT NULL,
  at         timestamptz NOT NULL, -- when it goes
  PRIMARY KEY (account_id, kind, channel)
);
