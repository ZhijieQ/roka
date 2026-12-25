CREATE SCHEMA roka_accounts;

-- Who can sign in. What somebody is called, and all else there is to know of him, is in a table of the system that uses this, by
-- this id.
CREATE TABLE roka_accounts.account (
  id         uuid PRIMARY KEY,
  kind       text NOT NULL CHECK (kind IN ('person', 'program')),
  state      text NOT NULL CHECK (state IN ('active', 'disabled', 'closed')),
  password   text, -- the hash, with what it cost; none for a program, and for somebody who has not set one yet
  created_at timestamptz NOT NULL,
  -- What he chose for what the program says to him (letters, notices). None: the one his request asks for, else the deployment's.
  language   text CHECK (language ~ '^[A-Za-z0-9]{1,8}(-[A-Za-z0-9]{1,8}){0,4}$'),
  -- The zone his browser last said it is in: moments are told him by it where the system knows of no place he belongs to.
  time_zone  text CHECK (length(time_zone) <= 64),
  CHECK (kind = 'person' OR password IS NULL)
);

-- When it was shut: for who asks what somebody could do on some day.
CREATE TABLE roka_accounts.shut (
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  begun_at   timestamptz NOT NULL,
  ended_at   timestamptz, -- none: it still is
  PRIMARY KEY (account_id, begun_at)
);

-- What somebody signs in by. An address is here only once he has shown that he reads what is sent there.
CREATE TABLE roka_accounts.login (
  value       text PRIMARY KEY CHECK (value = lower(value) AND length(value) BETWEEN 1 AND 254),
  kind        text NOT NULL CHECK (kind IN ('username', 'email')),
  account_id  uuid NOT NULL REFERENCES roka_accounts.account,
  verified_at timestamptz,
  bounced_at  timestamptz,                -- mail to it comes back for good: none goes there, until he has another
  bounces     integer NOT NULL DEFAULT 0, -- how often it did since some last went through: once may be the other side's mistake
  bounce_at   timestamptz,                -- when it last did: two long apart say nothing
  UNIQUE (account_id, kind),
  CHECK ((kind = 'email') = (value LIKE '%@%'))
);

-- Usernames of accounts that are closed: nobody else gets them.
CREATE TABLE roka_accounts.retired (mark bytea PRIMARY KEY, at timestamptz NOT NULL);

-- Every way in: the cookie of a browser, the token of a person's device (an app, a page served elsewhere), the key of a program, the
-- token of an AI assistant somebody let in, and what a person gave out himself for a script of his own. An assistant's lasts ten minutes (until); the one it renews it by is good once, and lasts
-- thirty days unused (refresh_until).
CREATE TABLE roka_accounts.session (
  id            uuid PRIMARY KEY,
  digest        bytea NOT NULL UNIQUE, -- SHA-256 of what was given out
  former        bytea,                 -- the one before it was renewed: pages that asked by it a moment ago may still look, no more
  former_until  timestamptz,
  kind          text NOT NULL CHECK (kind IN ('browser', 'device', 'program', 'own', 'assistant')),
  account_id    uuid NOT NULL REFERENCES roka_accounts.account,
  name          text CHECK (length(name) BETWEEN 1 AND 100), -- of a device or a key, as it was called
  agent         text NOT NULL DEFAULT '', -- what it began in
  permissions   text[],                   -- of a key: no more than these of what the account holds; none: all of it
  begun_at      timestamptz NOT NULL,
  seen_at       timestamptz NOT NULL,
  confirmed_at  timestamptz,              -- when he last showed that it is he; a code by text alone does not show it
  shown_anew_at timestamptz,              -- when he showed it anew since he came in, until that was used for one thing that asks for it alone
  second        boolean NOT NULL DEFAULT false, -- he showed a second factor, or somebody else vouched for him
  until         timestamptz,              -- of a key or an assistant: when it ends; the others end when unused or old
  created_by    uuid,
  vouched_by    uuid, -- of a key: who said later, as the account got more than he held who made it, that it stays
  looks_as      uuid REFERENCES roka_accounts.account, -- until then he sees what this one sees, and changes nothing
  looks_until   timestamptz,
  tools         text[],                   -- of an assistant: it reaches these alone
  client_id     uuid,
  refresh       bytea UNIQUE,             -- SHA-256 of the token it renews by
  refresh_until timestamptz,
  CONSTRAINT session_until CHECK ((kind IN ('program', 'own', 'assistant')) = (until IS NOT NULL)),
  CONSTRAINT session_confirmed CHECK (kind IN ('browser', 'device') OR (confirmed_at IS NULL AND shown_anew_at IS NULL)),
  CONSTRAINT session_assistant CHECK ((kind = 'assistant') = (tools IS NOT NULL AND client_id IS NOT NULL AND refresh IS NOT NULL AND refresh_until IS NOT NULL)),
  CONSTRAINT session_looks CHECK ((looks_as IS NULL) = (looks_until IS NULL) AND (looks_as IS NULL OR kind IN ('browser', 'device'))),
  CONSTRAINT session_name CHECK (kind = 'browser' OR name IS NOT NULL),
  CONSTRAINT session_permissions CHECK (kind IN ('program', 'own') OR permissions IS NULL)
);
CREATE INDEX session_account ON roka_accounts.session (account_id);
CREATE INDEX session_seen ON roka_accounts.session (seen_at) WHERE kind NOT IN ('program', 'own');
CREATE UNIQUE INDEX session_former ON roka_accounts.session (former) WHERE former IS NOT NULL;

-- Every token an assistant renewed by, as long as its session lasts: one shown again means somebody else has it, and the session
-- ends.
CREATE TABLE roka_accounts.renewed (
  digest     bytea PRIMARY KEY,
  session_id uuid NOT NULL REFERENCES roka_accounts.session ON DELETE CASCADE
);
CREATE INDEX renewed_session ON roka_accounts.renewed (session_id);

-- A link that was sent or given out, good once. One that went to nobody (the address has an account already, or none) is here
-- without a digest: it counts, and opens nothing.
--
-- `given`: who asked for it: the code of the system, a person who may give it to another (invites, manages accounts), somebody for his
-- own account, or anybody, not signed in. Each kind has its own share of the letters an address gets: nobody who only knows an address
-- keeps those from reaching it who may write to it.
CREATE TABLE roka_accounts.link (
  id         uuid PRIMARY KEY,
  purpose    text NOT NULL CHECK (purpose IN ('register', 'invite', 'recover', 'welcome', 'email', 'sign_in')),
  digest     bytea UNIQUE,
  address    text, -- where it went; none for one that was given into somebody's hand
  account_id uuid REFERENCES roka_accounts.account,
  given      text NOT NULL CHECK (given IN ('system', 'person', 'himself', 'anyone')),
  given_by   uuid,                         -- the person: he still has to hold what the account holds when it is used
  opens_to   text[] NOT NULL DEFAULT '{}', -- roles the code gave along with it, whatever he holds: they are not weighed
  source     inet,
  at         timestamptz NOT NULL,
  until      timestamptz NOT NULL, -- set to when it was used, or another took its place
  wrong      smallint NOT NULL DEFAULT 0 -- so often the second factor shown with it was wrong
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
  public     bytea NOT NULL,        -- what checks what it signs, and nothing else the device may have said of it
  counter    bigint NOT NULL,       -- how often it signed, where the device counts: one that goes back is a copy
  copies     boolean NOT NULL,      -- whether a password manager may take it to another device
  reached    text[] NOT NULL,       -- how the browser gets at it (internal, usb, hybrid)
  created_at timestamptz NOT NULL,
  used_at    timestamptz,
  doubted_at timestamptz            -- when he was last told that it may be another's as well, or is not what it was
);
CREATE INDEX passkey_account ON roka_accounts.passkey (account_id);

-- What a passkey is asked is held, sealed, by whoever asked, not here: anybody may ask. Only that one was answered is kept, until it
-- would be too old to be answered again.
CREATE TABLE roka_accounts.answered (
  id    uuid PRIMARY KEY,
  until timestamptz NOT NULL
);
CREATE INDEX answered_until ON roka_accounts.answered (until);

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
