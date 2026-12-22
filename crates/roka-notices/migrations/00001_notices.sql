CREATE SCHEMA roka_notices;

-- What somebody is told. It is in his inbox once it was looked whether he sees what it is about.
CREATE TABLE roka_notices.notice (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  kind       text NOT NULL,  -- what sort of thing happened: he chooses by it where else he is told
  text       text NOT NULL,
  link       text,           -- where he sees more, as whoever he is then
  about_kind text,           -- the record it is about, if any
  about_id   uuid,
  at         timestamptz NOT NULL,
  shown      boolean NOT NULL DEFAULT false,
  read_at    timestamptz,
  CHECK ((about_kind IS NULL) = (about_id IS NULL))
);
CREATE INDEX notice_inbox ON roka_notices.notice (account_id, id) WHERE shown;

-- Where else he is told of a sort of thing, beside the inbox.
CREATE TABLE roka_notices.choice (
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  kind       text NOT NULL,
  channel    text NOT NULL,
  PRIMARY KEY (account_id, kind, channel)
);

-- Each notice on each way out it went, or did not and why: no words of it.
CREATE TABLE roka_notices.sent (
  notice_id uuid NOT NULL,
  channel   text NOT NULL,
  outcome   text NOT NULL CHECK (outcome IN ('sent', 'not_seen', 'not_chosen')),
  at        timestamptz NOT NULL,
  PRIMARY KEY (notice_id, channel)
);
