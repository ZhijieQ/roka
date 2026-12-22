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
  way        text NOT NULL CHECK (way IN ('person', 'program', 'system')),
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
  acting_id  uuid,            -- who did it in truth, where that is another than account_id: one who came in as him, an assistant
  credential text,            -- what he showed: session, key; none for the system
  personal_of uuid,           -- whose personal data is in changes
  personal   text[],          -- which of changes are his personal data: they go when his account does
  CHECK (outcome <> 'done' OR codes = '{}'),
  CHECK ((way = 'system') = (cause <> '')),
  CHECK ((kind IS NULL) = (record_id IS NULL))
);
CREATE INDEX audit_record ON roka.audit (kind, record_id, id) WHERE record_id IS NOT NULL;
CREATE INDEX audit_account ON roka.audit (account_id, id) WHERE account_id IS NOT NULL;
CREATE INDEX audit_not_done ON roka.audit (id) WHERE outcome <> 'done';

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
  PRIMARY KEY (account_id, kind, record_id)
);
CREATE INDEX share_record ON roka.share (kind, record_id);

-- What is done again and again while the system runs: by one instance at a time, when it is due.
CREATE TABLE roka.round (
  name text PRIMARY KEY,
  at   timestamptz NOT NULL -- when it is due next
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

-- Where somebody who closed his account came from and with what: no more of it is in the audit. What he did stays, by his number.
CREATE FUNCTION roka.forget_account(p_account uuid, p_at timestamptz) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE n bigint;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM roka_accounts.account WHERE id = p_account AND state = 'closed') THEN
    RAISE EXCEPTION 'only of an account that is closed';
  END IF;
  PERFORM set_config('roka.removing', 'yes', true);
  UPDATE roka.audit SET address = NULL, agent = '', detail = NULL WHERE account_id = p_account;
  GET DIAGNOSTICS n = ROW_COUNT;
  -- What others did to what was his: his personal data goes out of what they changed.
  UPDATE roka.audit SET changes = changes - personal, personal = NULL, personal_of = NULL WHERE personal_of = p_account;
  PERFORM set_config('roka.removing', '', true);
  INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', p_account, n);
  RETURN n;
END $$;

-- The audit from before a moment, some of it at once; how many rows went. Never of the last half year, by the database's clock:
-- the program cannot make out that it is later.
CREATE FUNCTION roka.expire_audit(p_before timestamptz, p_most integer) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE n bigint;
BEGIN
  IF p_before > now() - interval '180 days' THEN
    RAISE EXCEPTION 'the audit of the last half year stays';
  END IF;
  PERFORM set_config('roka.removing', 'yes', true);
  WITH old AS (SELECT id FROM roka.audit WHERE at < p_before ORDER BY id LIMIT p_most)
  DELETE FROM roka.audit a USING old WHERE a.id = old.id;
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true);
  IF n > 0 THEN
    INSERT INTO roka.removal (at, what, rows) VALUES (now(), 'audit', n);
  END IF;
  RETURN n;
END $$;
