CREATE SCHEMA roka_hooks;

-- Where another system is told what became of records: what kinds, and as which account it sees them.
CREATE TABLE roka_hooks.hook (
  id            uuid PRIMARY KEY,
  url           text NOT NULL,
  kinds         text[] NOT NULL CHECK (cardinality(kinds) > 0),
  account_id    uuid NOT NULL, -- whose eyes: it is told only of what this account sees
  secret        bytea NOT NULL, -- sealed: what it is signed with
  older         bytea,          -- sealed: the one before, signed with as well until the other side has the new one
  older_until   timestamptz,
  on_since      timestamptz,    -- none: stopped, and what becomes of records is kept for when it is on again
  failing_since timestamptz,    -- the first failure since the last that went through
  failures      integer NOT NULL DEFAULT 0, -- tries that failed since then
  created_by    uuid NOT NULL,
  created_at    timestamptz NOT NULL,
  CHECK ((older IS NULL) = (older_until IS NULL))
);

-- Each change told to each hook, with how it went.
CREATE TABLE roka_hooks.delivery (
  id        uuid PRIMARY KEY,   -- webhook-id: the same however often it is sent
  hook_id   uuid NOT NULL REFERENCES roka_hooks.hook ON DELETE CASCADE,
  change_id uuid NOT NULL,      -- the line of the audit it tells
  kind      text NOT NULL,
  record_id uuid NOT NULL,
  op        text NOT NULL CHECK (op IN ('insert', 'update', 'delete')),
  version   bigint,
  at        timestamptz NOT NULL,
  state     text NOT NULL CHECK (state IN ('waiting', 'held', 'sent', 'failed', 'not_seen')),
  tries     integer NOT NULL DEFAULT 0,
  status    integer,            -- what the other side answered last
  error     text,               -- why it did not go through, in a few words
  sent_at   timestamptz,
  UNIQUE (hook_id, change_id)
);
CREATE INDEX delivery_hook ON roka_hooks.delivery (hook_id, id);
CREATE INDEX delivery_held ON roka_hooks.delivery (hook_id) WHERE state = 'held';
CREATE INDEX delivery_at ON roka_hooks.delivery (at);

-- How far the changes were read: all of transactions before `xid`, and of `xid` itself those up to `change_id`.
CREATE TABLE roka_hooks.cursor (
  name      text PRIMARY KEY,
  xid       xid8 NOT NULL,
  change_id uuid NOT NULL
);

-- Another system that sends here: as which account what it sends is done, and the secret it signs with.
CREATE TABLE roka_hooks.source (
  id         uuid PRIMARY KEY, -- worked out of the name: what is sealed is bound to it
  name       text NOT NULL UNIQUE,
  account_id uuid NOT NULL,
  secret     bytea NOT NULL -- sealed
);

-- What another system sent, as it came, once it was seen to be from it: done by a task, and left for a person where it cannot be.
CREATE TABLE roka_hooks.received (
  id       uuid PRIMARY KEY,
  source   text NOT NULL,
  their_id text NOT NULL CHECK (length(their_id) BETWEEN 1 AND 300), -- the same thing sent again has the same
  body     bytea NOT NULL,
  headers  jsonb NOT NULL,
  at       timestamptz NOT NULL,
  state    text NOT NULL CHECK (state IN ('waiting', 'done', 'stuck')),
  error    text,
  UNIQUE (source, their_id)
);
CREATE INDEX received_stuck ON roka_hooks.received (source, id) WHERE state = 'stuck';
CREATE INDEX received_at ON roka_hooks.received (at);
