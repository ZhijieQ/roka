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
  rests_until   timestamptz,    -- until when none is sent, for the other side is down
  created_by    uuid NOT NULL,
  vouched_by    uuid, -- who stands for it since: he changed it, or knew of it as the account got more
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
  next_at   timestamptz NOT NULL, -- when it is due: all that waits for a hook is sent by one task of the hook
  UNIQUE (hook_id, change_id)
);
CREATE INDEX delivery_hook ON roka_hooks.delivery (hook_id, id);
CREATE INDEX delivery_held ON roka_hooks.delivery (hook_id) WHERE state = 'held';
CREATE INDEX delivery_due ON roka_hooks.delivery (hook_id, next_at) WHERE state = 'waiting';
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
  secret     bytea NOT NULL, -- sealed
  set_by     uuid,           -- who gave the secret, and so has it
  vouched_by uuid            -- who stands for it since, as the account got more
);

-- What another system sent, as it came, once it was seen to be from it: done by a task, and left for a person where it cannot be.
CREATE TABLE roka_hooks.received (
  id       uuid PRIMARY KEY,
  source   text NOT NULL,
  their_id text NOT NULL, -- what that system calls it
  body     bytea,
  sealed   bytea,         -- the same, where what this source sends is kept sealed
  kept     jsonb NOT NULL, -- headers and the like that whoever does it asked for
  at       timestamptz NOT NULL,
  state    text NOT NULL CHECK (state IN ('waiting', 'done', 'stuck', 'dropped')),
  error    text,  -- why it was not done, for whoever reads the log
  refusal  jsonb, -- the same where it was refused: the code, and what is missing
  dropped  text,  -- why it is not wanted any more: it is known again where it comes once more, and not done
  -- Of what stopped the module it belongs to is told, once for each reason and day: for which it was told last (the code; empty
  -- where the program went wrong), and when.
  told_of  text,
  told_at  timestamptz,
  CHECK ((dropped IS NOT NULL) = (state = 'dropped')),
  CHECK ((body IS NULL) <> (sealed IS NULL))
);
CREATE INDEX received_stuck ON roka_hooks.received (source, id) WHERE state = 'stuck';
CREATE INDEX received_at ON roka_hooks.received (at);

-- That something came, by which it is known where it comes again: longer than what it was is kept.
CREATE TABLE roka_hooks.known (
  source   text NOT NULL,
  their_id text NOT NULL CHECK (length(their_id) BETWEEN 1 AND 300), -- the same thing sent again has the same
  until    timestamptz NOT NULL,
  PRIMARY KEY (source, their_id)
);
CREATE INDEX known_until ON roka_hooks.known (until);

-- How far what changed can be told: up to the oldest transaction still under way that writes in this database. The oldest of the
-- whole server (pg_snapshot_xmin) would wait for another database's transactions too, which can never write here: another
-- system's on a shared server, another test's. An in-progress transaction is of this database where a session here holds its
-- xid (pg_stat_activity, by the low 32 bits of the xid8), or it is prepared here. Sessions of other logins show no xid: everything
-- that writes the audit runs as the program's login.
CREATE FUNCTION roka_hooks.horizon() RETURNS xid8 LANGUAGE sql STABLE AS $$
  SELECT coalesce(min(x), pg_snapshot_xmax(pg_current_snapshot()))
  FROM pg_snapshot_xip(pg_current_snapshot()) AS x
  WHERE (x::text::numeric % 4294967296)::text IN (
    SELECT backend_xid::text FROM pg_stat_activity
    WHERE datname = current_database() AND backend_xid IS NOT NULL AND pid <> pg_backend_pid()
    UNION ALL
    SELECT transaction::text FROM pg_prepared_xacts WHERE database = current_database()
  )
$$;
