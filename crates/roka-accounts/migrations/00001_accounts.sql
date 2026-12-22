CREATE SCHEMA roka_accounts;

-- Who can sign in. What somebody is called, and all else there is to know of him, is in a table of the system that uses this, by
-- this id.
CREATE TABLE roka_accounts.account (
  id         uuid PRIMARY KEY,
  kind       text NOT NULL CHECK (kind IN ('person', 'program')),
  state      text NOT NULL CHECK (state IN ('active', 'disabled', 'closed')),
  password   text, -- the hash, with what it cost; none for a program, and for somebody who has not set one yet
  created_at timestamptz NOT NULL,
  CHECK (kind = 'person' OR password IS NULL)
);

-- What somebody signs in by. An address is here only once he has shown that he reads what is sent there.
CREATE TABLE roka_accounts.login (
  value       text PRIMARY KEY CHECK (value = lower(value) AND length(value) BETWEEN 1 AND 254),
  kind        text NOT NULL CHECK (kind IN ('username', 'email')),
  account_id  uuid NOT NULL REFERENCES roka_accounts.account,
  verified_at timestamptz,
  UNIQUE (account_id, kind),
  CHECK ((kind = 'email') = (value LIKE '%@%'))
);

-- Usernames of accounts that are closed: nobody else gets them.
CREATE TABLE roka_accounts.retired (mark bytea PRIMARY KEY, at timestamptz NOT NULL);

-- Every way in: the cookie of a browser, the token of a person's device (an app, a page served elsewhere), the key of a program.
CREATE TABLE roka_accounts.session (
  id           uuid PRIMARY KEY,
  digest       bytea NOT NULL UNIQUE, -- SHA-256 of what was given out
  kind         text NOT NULL CHECK (kind IN ('browser', 'device', 'program')),
  account_id   uuid NOT NULL REFERENCES roka_accounts.account,
  name         text CHECK (length(name) BETWEEN 1 AND 100), -- of a device or a key, as it was called
  agent        text NOT NULL DEFAULT '', -- what it began in
  permissions  text[],                   -- of a key: no more than these of what the account holds; none: all of it
  begun_at     timestamptz NOT NULL,
  seen_at      timestamptz NOT NULL,
  confirmed_at timestamptz,              -- when he last showed that it is he; never for a program
  second       boolean NOT NULL DEFAULT false, -- he showed a second factor, or somebody else vouched for him
  until        timestamptz,              -- of a key: when it ends; the others end when unused or old
  created_by   uuid,
  CHECK ((kind = 'program') = (until IS NOT NULL)),
  CHECK ((kind = 'program') = (confirmed_at IS NULL)),
  CHECK (kind = 'browser' OR name IS NOT NULL),
  CHECK (kind = 'program' OR permissions IS NULL)
);
CREATE INDEX session_account ON roka_accounts.session (account_id);
CREATE INDEX session_seen ON roka_accounts.session (seen_at) WHERE kind <> 'program';

-- A link that was sent or given out, good once. One that went to nobody (the address has an account already, or none) is here
-- without a digest: it counts, and opens nothing.
CREATE TABLE roka_accounts.link (
  id         uuid PRIMARY KEY,
  purpose    text NOT NULL CHECK (purpose IN ('register', 'invite', 'recover', 'welcome', 'email')),
  digest     bytea UNIQUE,
  address    text, -- where it went; none for one that was given into somebody's hand
  account_id uuid REFERENCES roka_accounts.account,
  source     inet,
  at         timestamptz NOT NULL,
  until      timestamptz NOT NULL -- set to when it was used, or another took its place
);
CREATE INDEX link_address ON roka_accounts.link (address, at);
CREATE INDEX link_source ON roka_accounts.link (source, at) WHERE source IS NOT NULL;
CREATE INDEX link_account ON roka_accounts.link (account_id) WHERE account_id IS NOT NULL;

-- What a telephone works codes out from. `pending` is one of which he has not shown yet that he has it.
CREATE TABLE roka_accounts.factor (
  account_id uuid PRIMARY KEY REFERENCES roka_accounts.account,
  secret     bytea, -- sealed
  since      timestamptz,
  step       bigint NOT NULL DEFAULT 0, -- of the last code used: none is good twice
  pending    bytea, -- sealed
  CHECK ((secret IS NULL) = (since IS NULL))
);
CREATE TABLE roka_accounts.recovery_code ( -- written down for the day the telephone is lost, good once
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  code       bytea NOT NULL -- sealed
);
CREATE INDEX recovery_code_account ON roka_accounts.recovery_code (account_id);

CREATE TABLE roka_accounts.attempt ( -- to sign in, until it went well
  id     bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  login  bytea NOT NULL, -- a mark of it: people type their password there
  source inet,           -- where one that went wrong came from; none when somebody signed in shows that it is he
  at     timestamptz NOT NULL
);
CREATE INDEX attempt_login ON roka_accounts.attempt (login, at);
CREATE INDEX attempt_source ON roka_accounts.attempt (source, at) WHERE source IS NOT NULL;

-- Who an account is where somebody else vouches for it: by its number there, which is never given to another, not by what it is
-- called.
CREATE TABLE roka_accounts.identity (
  issuer     text NOT NULL,
  subject    text NOT NULL CHECK (length(subject) BETWEEN 1 AND 255),
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  since      timestamptz NOT NULL,
  PRIMARY KEY (issuer, subject),
  UNIQUE (issuer, account_id)
);

-- A passkey: a key of his device or of his password manager, held there; here only what checks it.
CREATE TABLE roka_accounts.passkey (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  name       text NOT NULL,
  key_id     bytea NOT NULL UNIQUE, -- the credential's own id
  key        jsonb NOT NULL,        -- what checks it, and its counter
  created_at timestamptz NOT NULL,
  used_at    timestamptz
);
CREATE INDEX passkey_account ON roka_accounts.passkey (account_id);

-- What a passkey was asked, until it answers: good once, for a few minutes.
CREATE TABLE roka_accounts.ceremony (
  id         uuid PRIMARY KEY,
  purpose    text NOT NULL CHECK (purpose IN ('register', 'sign_in', 'confirm')),
  account_id uuid REFERENCES roka_accounts.account,
  state      jsonb NOT NULL,
  until      timestamptz NOT NULL
);
CREATE INDEX ceremony_until ON roka_accounts.ceremony (until);
