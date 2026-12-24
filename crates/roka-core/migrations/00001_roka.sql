CREATE SCHEMA roka;

-- The letters of a text in pairs, and every one that is not of ASCII by itself: what an index holds by which something is found by
-- what somebody types: CREATE INDEX ... USING gin (roka.letter_pairs(name)). In Chinese two letters are a word already; those of
-- pg_trgm are three long. A loop: the same in one statement takes eight times as long, and it is done at every write.
CREATE FUNCTION roka.letter_pairs(words text) RETURNS text[] IMMUTABLE STRICT PARALLEL SAFE LANGUAGE plpgsql AS $$
DECLARE
  letter text;
  before text;
  pairs  text[] := '{}';
BEGIN
  FOREACH letter IN ARRAY coalesce(string_to_array(lower(words), NULL), '{}') LOOP
    IF ascii(letter) <= 32 OR ascii(letter) IN (160, 12288) THEN -- a blank
      before := NULL;
      CONTINUE;
    END IF;
    IF before IS NOT NULL THEN
      pairs := pairs || (before || letter);
    END IF;
    IF ascii(letter) > 127 THEN
      pairs := pairs || letter;
    END IF;
    before := letter;
  END LOOP;
  RETURN pairs;
END $$;
-- What of them something has to have for all these words. Of a word longer than one letter only the pairs: the database takes each to
-- be there or not whatever the others are, and would think there are none with `上`, `海` and `上海` where there are many. Here, for
-- it to make small letters of large ones as the index did.
CREATE FUNCTION roka.wanted_pairs(words text[]) RETURNS text[] IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql AS $$
  SELECT coalesce(array_agg(pair), '{}') FROM unnest(words) AS word, unnest(roka.letter_pairs(word)) AS pair
  WHERE char_length(pair) > 1 OR char_length(word) = 1
$$;

-- What was answered to a request, for when it comes again.
CREATE TABLE roka.request (
  account_id uuid NOT NULL, -- zeros for somebody who is not signed in
  action     text NOT NULL,
  key        text NOT NULL,
  print      bytea NOT NULL,
  kept       jsonb NOT NULL,
  at         timestamptz NOT NULL,
  PRIMARY KEY (account_id, action, key)
);
CREATE INDEX request_at ON roka.request (at);

-- What was done, refused and failed. Its ids are in the order of their moments: it is read by them.
CREATE TABLE roka.audit (
  id         uuid PRIMARY KEY,
  at         timestamptz NOT NULL,
  action     text NOT NULL,
  outcome    text NOT NULL CHECK (outcome IN ('done', 'refused', 'failed')),
  codes      text[] NOT NULL, -- why not
  account_id uuid,
  way        text NOT NULL CHECK (way IN ('person', 'program', 'system', 'assistant')),
  key_id     uuid,            -- the key of a program
  cause      text NOT NULL,   -- what did it when it was the system
  kind       text,            -- what it was done to
  record_id  uuid,
  op         text CHECK (op IN ('insert', 'update', 'delete')), -- what became of it
  CHECK (op IS NULL OR record_id IS NOT NULL),
  changes    jsonb,           -- field: [before, after]
  detail     jsonb,
  address    inet,
  agent      text NOT NULL,
  trace      uuid,            -- the request, as in the log
  acting_id  uuid,            -- who it was in truth, where that is another than account_id: one who looked as him
  credential text,            -- what he showed: session, key; none for the system
  grants     uuid[] NOT NULL DEFAULT '{}', -- by which of his grants, or of whom he did it for (account_id); none where by no grant
  personal_of uuid,           -- whose personal data is in changes
  personal   text[],          -- which of changes are his personal data: they go when his account does
  -- The transaction it was written in: what became of records is read in the order it can be known. A transaction older than every
  -- one still under way adds nothing more, so whoever reads up to there misses nothing.
  xid        xid8 NOT NULL DEFAULT pg_current_xact_id(),
  CHECK (outcome <> 'done' OR codes = '{}'),
  CHECK ((way = 'system') = (cause <> '')),
  CHECK ((kind IS NULL) = (record_id IS NULL))
);
CREATE INDEX audit_record ON roka.audit (kind, record_id, id) WHERE record_id IS NOT NULL;
CREATE INDEX audit_account ON roka.audit (account_id, id) WHERE account_id IS NOT NULL;
CREATE INDEX audit_not_done ON roka.audit (id) WHERE outcome <> 'done';
CREATE INDEX audit_changes ON roka.audit (xid, id) WHERE op IS NOT NULL;
CREATE INDEX audit_personal ON roka.audit (personal_of) WHERE personal_of IS NOT NULL;

CREATE FUNCTION roka.audit_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- But by the functions below, which belong to who owns the table: whoever else says this is none of them.
  IF current_setting('roka.removing', true) = 'yes' AND pg_has_role(current_user, (SELECT relowner FROM pg_class WHERE oid = TG_RELID), 'USAGE') THEN
    RETURN NULL;
  END IF;
  RAISE EXCEPTION 'the audit is only added to';
END $$;
CREATE TRIGGER audit_is_kept BEFORE UPDATE OR DELETE OR TRUNCATE ON roka.audit
  FOR EACH STATEMENT EXECUTE FUNCTION roka.audit_is_kept();

-- One record shared with one account by itself.
CREATE TABLE roka.share (
  account_id  uuid NOT NULL,
  kind        text NOT NULL,
  record_id   uuid NOT NULL,
  permissions text[] NOT NULL CHECK (permissions <> '{}'),
  until       timestamptz,
  given_by    uuid,
  given_at    timestamptz NOT NULL,
  -- By hand (the routes of roka-permissions), or by the system as part of what it does (tx.share): each takes back its own, and
  -- neither takes the other's place.
  source      text NOT NULL DEFAULT 'person' CHECK (source IN ('person', 'system')),
  PRIMARY KEY (account_id, kind, record_id, source)
);
CREATE INDEX share_record ON roka.share (kind, record_id);
CREATE INDEX share_until ON roka.share (until) WHERE until IS NOT NULL;

-- What is done again and again while the system runs: by one instance at a time, when it is due. One row for each, however often it
-- fails.
CREATE TABLE roka.round (
  name       text PRIMARY KEY,
  due        timestamptz NOT NULL,      -- the first of its times that is not done
  at         timestamptz NOT NULL,      -- not before: when it is due, and later where it went wrong
  until      timestamptz,               -- while an instance does it: until when it is its
  tries      bigint NOT NULL DEFAULT 0, -- so often taken up since it last went well, or since it was let be until its next time
  silent     bigint NOT NULL DEFAULT 0, -- so often taken up without a word of how it went: what ends the program says none
  failed     text,                      -- why, the last time
  since      timestamptz,               -- since when it has not gone well
  away       text,                      -- the other system that could not be reached, where that is why
  went       timestamptz,               -- when it last went well
  took       double precision,          -- and how long that took, in seconds
  paused_at  timestamptz,               -- a person has it wait
  paused_by  uuid,
  paused_why text,
  CHECK ((paused_at IS NULL) = (paused_why IS NULL))
);

-- What a new database was filled with to look at, in development: its accounts are of nobody.
CREATE TABLE roka.seed (
  name     text PRIMARY KEY,
  begun_at timestamptz NOT NULL,
  done_at  timestamptz
);

-- What the people who run the system have set while it runs: for everything, or for one place.
CREATE TABLE roka.setting (
  name       text NOT NULL,
  place_kind text,
  place_id   uuid,
  value      jsonb NOT NULL,
  changed_by uuid,
  changed_at timestamptz NOT NULL,
  CHECK ((place_kind IS NULL) = (place_id IS NULL)),
  UNIQUE NULLS NOT DISTINCT (name, place_kind, place_id)
);

-- The first letter of a text and dots: what who may not see it whole sees of it.
CREATE FUNCTION roka.cover(words text) RETURNS text IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql AS $$
  SELECT CASE WHEN length(words) <= 1 THEN '••••' ELSE left(words, 1) || '••••' END
$$;

-- What was taken out of the audit, by which of the functions below and why. Only added to.
CREATE TABLE roka.removal (
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  at         timestamptz NOT NULL,
  what       text NOT NULL CHECK (what IN ('account', 'audit')),
  account_id uuid,
  rows       bigint NOT NULL
);

-- Where somebody who closed his account came from and with what, and his personal data in what others changed of his: no more of it
-- is in the audit. What he did stays, by his number. So many lines at once, from `p_after` on; `last` is where to go on from, and
-- nothing once all of it is done.
CREATE FUNCTION roka.forget_account(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  own   uuid[];
  other bigint;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM roka_accounts.account WHERE id = p_account AND state = 'closed') THEN
    RAISE EXCEPTION 'only of an account that is closed';
  END IF;
  PERFORM set_config('roka.removing', 'yes', true);
  own := ARRAY(SELECT id FROM roka.audit WHERE account_id = p_account AND id > p_after ORDER BY id LIMIT p_most);
  UPDATE roka.audit SET address = NULL, agent = '', detail = NULL WHERE id = ANY (own);
  WITH these AS (SELECT id FROM roka.audit WHERE personal_of = p_account LIMIT p_most)
  UPDATE roka.audit a SET changes = changes - personal, personal = NULL, personal_of = NULL FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS other = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true);
  cleared := cardinality(own) + other;
  IF cardinality(own) >= p_most OR other >= p_most THEN
    last := coalesce(own[cardinality(own)], p_after);
  END IF;
  IF cleared > 0 OR p_after = '00000000-0000-0000-0000-000000000000' THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', p_account, cleared);
  END IF;
END $$;

-- The audit from before a moment, some of it at once; how many rows went. Never of the last half year, by the database's clock:
-- the program cannot make out that it is later. Looked for among the ids of those that are old enough, which are in the order of
-- their moments: by the time alone, the last that go are looked for through all that stays.
CREATE FUNCTION roka.expire_audit(p_before timestamptz, p_most integer) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  n bigint;
  -- Above every id made before this moment.
  above uuid := rpad(lpad(to_hex((extract(epoch FROM p_before) * 1000)::bigint + 1), 12, '0'), 32, '0')::uuid;
BEGIN
  IF p_before > now() - interval '180 days' THEN
    RAISE EXCEPTION 'the audit of the last half year stays';
  END IF;
  PERFORM set_config('roka.removing', 'yes', true);
  WITH old AS (SELECT id FROM roka.audit WHERE id < above AND at < p_before ORDER BY id LIMIT p_most)
  DELETE FROM roka.audit a USING old WHERE a.id = old.id;
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true);
  IF n > 0 THEN
    INSERT INTO roka.removal (at, what, rows) VALUES (now(), 'audit', n);
  END IF;
  RETURN n;
END $$;

-- The transaction numbers of another cluster: a database put back from a copy counts its transactions anew, from below the numbers
-- it brought along. All that was done before it is then of one moment (0), in the order of its ids, and comes before whatever is
-- done from now on. Some of it at once, the lowest first: until all of it is through, the highest still says that it is not. How
-- many lines it moved; none where the numbers are of this cluster, as nearly always.
CREATE FUNCTION roka.rebase_xids(p_most integer) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE n bigint;
BEGIN
  -- One program at a time: another that finds it still to be done finds it done once it has waited.
  IF NOT coalesce((SELECT xid FROM roka.audit WHERE op IS NOT NULL ORDER BY xid DESC, id DESC LIMIT 1) >= pg_snapshot_xmax(pg_current_snapshot()), false) THEN
    RETURN 0;
  END IF;
  PERFORM pg_advisory_xact_lock(hashtextextended('roka.rebase_xids', 0));
  IF NOT coalesce((SELECT xid FROM roka.audit WHERE op IS NOT NULL ORDER BY xid DESC, id DESC LIMIT 1) >= pg_snapshot_xmax(pg_current_snapshot()), false) THEN
    RETURN 0;
  END IF;
  PERFORM set_config('roka.removing', 'yes', true);
  WITH these AS (SELECT id FROM roka.audit WHERE op IS NOT NULL AND xid > '0'::xid8 ORDER BY xid, id LIMIT p_most)
  UPDATE roka.audit a SET xid = '0'::xid8 FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true);
  RETURN n;
END $$;

-- Numberings without gaps (tx.gapless_number): the last number given of each, as what gave it was committed. They run on per
-- segment (a year, a company; '' where there is none).
CREATE TABLE roka.numbering (
  name    text NOT NULL,
  segment text NOT NULL,
  last    bigint NOT NULL CHECK (last >= 0),
  PRIMARY KEY (name, segment)
);

-- For a migration of a system that counted a numbering itself before: it goes on after `p_last`, never back.
CREATE FUNCTION roka.numbering_start(p_numbering text, p_segment text, p_last bigint) RETURNS void
LANGUAGE sql AS $$
  INSERT INTO roka.numbering (name, segment, last) VALUES (p_numbering, p_segment, p_last)
  ON CONFLICT (name, segment) DO UPDATE SET last = GREATEST(roka.numbering.last, excluded.last)
$$;

-- For a migration that moves a numbering to a sequence of its module (tx.sequence_number): the last number it gave in any
-- segment, 0 where it gave none, to go on after.
CREATE FUNCTION roka.numbering_last(p_numbering text) RETURNS bigint
LANGUAGE sql STABLE AS $$
  SELECT coalesce(max(n.last), 0) FROM roka.numbering n WHERE n.name = p_numbering
$$;

-- The days the firm has filled in: off on a weekday, or working on a weekend. Every other day is as the week has it: Monday to
-- Friday working. A place may have its own calendar: a day filled in for it counts there and in what is within it, before what is
-- filled in for all.
CREATE TABLE roka.work_day (
  day        date NOT NULL,
  working    boolean NOT NULL,
  hours      jsonb,     -- its own hours, where it has not the usual ones: [{"from": "09:00:00", "to": "12:00:00"}]
  place_kind text,
  place_id   uuid,
  changed_by uuid,
  changed_at timestamptz NOT NULL,
  CHECK (hours IS NULL OR working),
  CHECK ((place_kind IS NULL) = (place_id IS NULL)),
  UNIQUE NULLS NOT DISTINCT (day, place_kind, place_id)
);

-- Tokens other systems gave for a while (roka::tokens), for all instances.
CREATE TABLE roka.token (
  id            uuid PRIMARY KEY, -- worked out of the name: what is sealed is bound to it
  name          text NOT NULL,
  sealed        bytea,       -- none: the first is being got
  renew_at      timestamptz, -- from when on another is to be got, while this one still holds
  until         timestamptz,
  getting_until timestamptz, -- until when it is for one instance to get it, and for no other
  CHECK ((sealed IS NULL) = (renew_at IS NULL) AND (sealed IS NULL) = (until IS NULL))
);
