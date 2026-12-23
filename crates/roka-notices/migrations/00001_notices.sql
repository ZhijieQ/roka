CREATE SCHEMA roka_notices;

-- What somebody is told. It is in his inbox once it was looked whether he sees what it is about.
CREATE TABLE roka_notices.notice (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  kind       text NOT NULL,  -- what sort of thing happened: he chooses by it where else he is told
  said       jsonb NOT NULL, -- a key with what goes in, put in the words of whoever reads it when he does; or words as they are
  link       text,           -- where he sees more, as whoever he is then
  about_kind text,           -- the record it is about, if any
  about_id   uuid,
  at         timestamptz NOT NULL,
  shown      boolean NOT NULL DEFAULT false,
  read_at    timestamptz,
  CHECK ((about_kind IS NULL) = (about_id IS NULL))
);
CREATE INDEX notice_inbox ON roka_notices.notice (account_id, id) WHERE shown;
CREATE INDEX notice_unread ON roka_notices.notice (account_id) WHERE shown AND read_at IS NULL;
CREATE INDEX notice_at ON roka_notices.notice (at);

-- Where else he is told of a sort of thing, beside the inbox.
CREATE TABLE roka_notices.choice (
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  kind       text NOT NULL,
  channel    text NOT NULL,
  PRIMARY KEY (account_id, kind, channel)
);

-- Who has said himself where else he is told: for the others, the ways the system gives a sort of thing by default.
CREATE TABLE roka_notices.chose (
  account_id uuid PRIMARY KEY REFERENCES roka_accounts.account
);

-- Hours of each day, where he is, in which nothing but the inbox tells him anything.
CREATE TABLE roka_notices.quiet (
  account_id uuid PRIMARY KEY REFERENCES roka_accounts.account,
  starts     time NOT NULL,
  ends       time NOT NULL, -- earlier than starts: over midnight
  zone       text NOT NULL,
  CHECK (starts <> ends)
);

-- Each notice on each way out it went on, no words of it. Held: it waits for the end of ten minutes after the last of its sort that
-- went to him that way, and goes with the others then (gathered).
CREATE TABLE roka_notices.sent (
  notice_id  uuid NOT NULL,
  channel    text NOT NULL,
  account_id uuid NOT NULL,
  kind       text NOT NULL,
  outcome    text NOT NULL CHECK (outcome IN ('sent', 'held', 'gathered')),
  at         timestamptz NOT NULL,
  PRIMARY KEY (notice_id, channel)
);
CREATE INDEX sent_lately ON roka_notices.sent (account_id, kind, channel, at);
CREATE INDEX sent_at ON roka_notices.sent (at);
