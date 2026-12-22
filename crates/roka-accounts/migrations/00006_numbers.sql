-- The telephone number somebody may sign in by, with a code that is sent to it: only once he has shown that he reads what is sent
-- there. It is no login beside a password, and one account has it at a time: a number that is given up goes to somebody else.
CREATE TABLE roka_accounts.number (
  account_id uuid PRIMARY KEY REFERENCES roka_accounts.account,
  value      text NOT NULL UNIQUE CHECK (value ~ '^\+[1-9][0-9]{6,14}$'),
  since      timestamptz NOT NULL
);

-- A code somebody asked for: good once, for a few minutes and a few tries. One of a number that is nobody's is here too, without a
-- code: it counts, and is always wrong.
CREATE TABLE roka_accounts.text_code (
  id         uuid PRIMARY KEY,
  purpose    text NOT NULL CHECK (purpose IN ('sign_in', 'number')),
  number     text NOT NULL,
  account_id uuid REFERENCES roka_accounts.account, -- whom it lets in, or whose the number is to be
  code       bytea,                                 -- a mark of it
  tries      integer NOT NULL DEFAULT 0,
  source     inet,
  at         timestamptz NOT NULL,
  sent_at    timestamptz,
  until      timestamptz NOT NULL                   -- set to when it was used
);
CREATE INDEX text_code_number ON roka_accounts.text_code (number, at);
CREATE INDEX text_code_source ON roka_accounts.text_code (source, at) WHERE source IS NOT NULL;
CREATE INDEX text_code_account ON roka_accounts.text_code (account_id) WHERE account_id IS NOT NULL;
CREATE INDEX text_code_sent ON roka_accounts.text_code (sent_at) WHERE sent_at IS NOT NULL;

-- A session begun by such a code alone has not shown that it is he: whoever has his number for a day has it too.
ALTER TABLE roka_accounts.session
  DROP CONSTRAINT session_confirmed,
  ADD CONSTRAINT session_confirmed CHECK (kind IN ('browser', 'device') OR confirmed_at IS NULL);
