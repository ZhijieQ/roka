-- What is older still is pressed: some hundred records with all that is theirs, or some hundred rows, in one block that only the
-- program can read. Everything that writes here does so by the functions below.
CREATE SCHEMA roka_cold;
CREATE SEQUENCE roka_cold.batch;

ALTER TABLE roka.warm_link
  ADD cold  boolean NOT NULL DEFAULT false, -- its rows may be pressed into blocks
  ADD usual text,                           -- the date by which they are mostly looked for
  ADD by    text;                           -- the column by which rows that are no record's are found in a block

ALTER TABLE roka.old_state
  ADD unpacks_at timestamptz, -- all that is pressed is to come out of its blocks
  ADD unpacks_by uuid,
  ADD CHECK ((unpacks_at IS NULL) = (unpacks_by IS NULL));

-- Which block a row that is put aside came out of (`roka.warm_make` gives it to those that come).
DO $$
DECLARE
  t record;
BEGIN
  FOR t IN SELECT c.oid::regclass AS warm FROM pg_class c WHERE c.relnamespace = 'roka_warm'::regnamespace AND c.relkind = 'r' LOOP
    EXECUTE format('ALTER TABLE %s ADD roka_cold_block bigint', t.warm);
  END LOOP;
END $$;

DROP FUNCTION roka.warm_last, roka.warm_keys;

CREATE TABLE roka_cold.block (
  id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  kind    text NOT NULL,
  batch   bigint NOT NULL,          -- those that were pressed together
  edition integer NOT NULL DEFAULT 1, -- goes up when it is written anew
  records integer NOT NULL,
  rows    integer NOT NULL,
  low     uuid NOT NULL,            -- the least and the greatest id of a record in it, or of a row that is no record's
  high    uuid NOT NULL,
  first   uuid,                     -- the same of what its rows are found by (`warm_link.by`)
  last    uuid,
  since   timestamptz,              -- the earliest and the latest of the date its records are mostly looked for by
  until   timestamptz,
  dates   jsonb NOT NULL DEFAULT '{}', -- the same of every date of theirs, by column
  names   bytea NOT NULL,           -- a filter of the ids that are named in it: whether one certainly is not
  keys    text[] NOT NULL DEFAULT '{}', -- the names of the keys by which what is sealed in it is
  shapes  jsonb NOT NULL,           -- by table: which edition of its columns
  size    integer NOT NULL,         -- of what is in it, before it was pressed
  sum     bytea NOT NULL CHECK (length(sum) = 32), -- SHA-256 of the body
  body    bytea NOT NULL,           -- zstd
  rebased boolean NOT NULL DEFAULT false, -- the transactions in it are of another count, and before all of this one
  at      timestamptz NOT NULL
);
ALTER TABLE roka_cold.block ALTER body SET STORAGE EXTERNAL;
CREATE INDEX ON roka_cold.block (kind, until DESC, id DESC);
CREATE INDEX ON roka_cold.block (kind, high DESC);
CREATE INDEX ON roka_cold.block (kind, last, first);

-- What lies in a block and does not count any more: it came back.
CREATE TABLE roka_cold.void (
  block bigint NOT NULL REFERENCES roka_cold.block ON DELETE CASCADE,
  id    uuid NOT NULL,
  PRIMARY KEY (block, id)
);

-- What would not come out of a block as it went in: it stays where it is.
CREATE TABLE roka_cold.stays (
  kind text NOT NULL,
  id   uuid NOT NULL,
  PRIMARY KEY (kind, id)
);

-- What pressed rows point to, each once: it cannot be deleted.
CREATE TABLE roka_cold.point (
  "table" text NOT NULL,
  columns text[] NOT NULL,
  key     text NOT NULL,
  PRIMARY KEY ("table", columns, key)
);

-- How a table that is pressed looked, each time its columns became others, and what one column or another is made from as it stood
-- before (`old`): a block is read as it was written, and becomes what the table is now.
CREATE TABLE roka_cold.shape (
  "table" text NOT NULL,
  edition integer NOT NULL,
  columns jsonb NOT NULL,           -- [[name, type, number], ...]
  made    jsonb NOT NULL,           -- those the database works out by itself, with how
  becomes jsonb NOT NULL DEFAULT '{}',
  PRIMARY KEY ("table", edition)
);
-- What a migration said of it; it is asked for once the file has run.
CREATE TABLE roka_cold.told (
  "table" text PRIMARY KEY,
  becomes jsonb NOT NULL
);

-- Whoever goes is taken out of the blocks one after the other. Until that is done, this is done to each that is read.
CREATE TABLE roka_cold.forget (
  id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  account uuid NOT NULL,
  kind    text NOT NULL,
  "table" text NOT NULL,
  his     text NOT NULL,            -- which rows are his, he being $1
  sets    jsonb,                    -- what becomes of their columns; none: they go
  heads   jsonb,                    -- where the block does not say whose they are: the table of the records they belong to, and whose those are
  still   text,                     -- something of him is yet to go from the table itself while this holds of any row
  names   jsonb,                    -- the fields that name what was only its record's, the column with the id of that, and its kind
  done    bigint NOT NULL DEFAULT 0, -- up to this block
  rows    bigint NOT NULL DEFAULT 0,
  at      timestamptz NOT NULL
);
CREATE INDEX ON roka_cold.forget (kind);

-- What is left in a table of a record that was pressed whole.
CREATE FUNCTION roka.cold_of(p_table text) RETURNS text IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql AS $$
  SELECT 'roka_cold.' || quote_ident(p_table)
$$;

CREATE FUNCTION roka.warm_keys(p_table text) RETURNS TABLE (name text, says text, own text[], target text, theirs text[], onto text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT k.conname::text, replace(pg_get_constraintdef(k.oid), ' NOT VALID', ''),
    ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY AS u(n, i) JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.n ORDER BY i),
    (SELECT l."table" FROM roka.warm_link l WHERE to_regclass(l."table") = k.confrelid LIMIT 1),
    ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY AS u(n, i) JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.n ORDER BY i),
    (SELECT format('%I.%I', n.nspname, c.relname) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = k.confrelid)
  FROM pg_constraint k WHERE k.conrelid = to_regclass(p_table) AND k.contype = 'f'
$$;

-- Has the warm tables there are fit their hot ones: what a child table does not take over by itself.
CREATE OR REPLACE FUNCTION roka.warm_fit() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  t     record;
  k     record;
  body  text;
  twice boolean;
BEGIN
  FOR t IN
    SELECT DISTINCT l."table" AS name, to_regclass(l."table") AS hot, s.side, s.whole, s.schema FROM roka.warm_link l,
      LATERAL (VALUES (roka.warm_of(l."table"), true, 'roka_warm'), (roka.cold_of(l."table"), false, 'roka_cold')) AS s (side, whole, schema)
    WHERE to_regclass(l."table") IS NOT NULL AND to_regclass(s.side) IS NOT NULL ORDER BY 1, 3
  LOOP
    FOR k IN
      WITH wanted AS (
        SELECT one, tail, index FROM roka.warm_indexes(t.hot::text) WHERE t.whole OR one
        UNION ALL SELECT false, 'USING brin (roka_warm_since)', NULL WHERE t.whole
        UNION ALL SELECT DISTINCT false, format('USING btree (%I)', l.moment), NULL::oid FROM roka.warm_link l
          WHERE t.whole AND l."table" = t.name AND l.nth = 0
            AND NOT EXISTS (SELECT FROM roka.warm_indexes(t.hot::text) i WHERE i.tail = format('USING btree (%I)', l.moment))
      ), have AS (SELECT name, one, tail FROM roka.warm_indexes(t.side))
      SELECT NULL AS name, w.one, w.tail, w.index FROM (SELECT DISTINCT ON (one, tail) * FROM wanted) w
        WHERE NOT EXISTS (SELECT FROM have h WHERE (h.one, h.tail) = (w.one, w.tail))
      UNION ALL SELECT h.name, h.one, h.tail, NULL FROM have h
        WHERE NOT EXISTS (SELECT FROM wanted w WHERE (h.one, h.tail) = (w.one, w.tail))
    LOOP
      IF k.name IS NOT NULL THEN
        EXECUTE format('DROP INDEX %I.%I', t.schema, k.name);
        CONTINUE;
      END IF;
      EXECUTE format('CREATE %sINDEX ON %s %s', CASE WHEN k.one THEN 'UNIQUE ' ELSE '' END, t.side, k.tail);
      IF k.one THEN
        SELECT format('SELECT EXISTS (SELECT FROM (SELECT %1$s FROM ONLY %2$s%4$s) h (%5$s) JOIN (SELECT %1$s FROM %3$s%4$s) c (%5$s) USING (%5$s))',
            string_agg(pg_get_indexdef(k.index, i, false), ', ' ORDER BY i), t.hot, t.side,
            coalesce(' WHERE ' || pg_get_expr(x.indpred, x.indrelid), ''), string_agg('k' || i, ', ' ORDER BY i))
          INTO body FROM pg_index x, generate_series(1, x.indnkeyatts) AS i WHERE x.indexrelid = k.index GROUP BY x.indpred, x.indrelid;
        EXECUTE body INTO twice;
        IF twice THEN
          RAISE EXCEPTION 'what is to be there once in % is there in what is old too: %', t.name, k.tail;
        END IF;
      END IF;
    END LOOP;
  END LOOP;

  FOR t IN
    SELECT DISTINCT "table" AS name, to_regclass("table") AS hot, roka.warm_of("table") AS warm FROM roka.warm_link
    WHERE to_regclass("table") IS NOT NULL AND to_regclass(roka.warm_of("table")) IS NOT NULL ORDER BY 1
  LOOP
    FOR k IN
      WITH wanted AS (
        SELECT says FROM roka.warm_keys(t.hot::text) WHERE target IS NULL
        UNION SELECT format('FOREIGN KEY (%I) REFERENCES %s(id)', l.via, roka.warm_of(up."table"))
          FROM roka.warm_link l JOIN roka.warm_link up ON up.kind = l.kind AND up.nth = l.under
          JOIN roka.warm_keys(t.hot::text) h ON h.own = ARRAY[l.via] AND h.target = up."table" AND h.theirs = '{id}'
          WHERE l."table" = t.name AND l.among IS NULL AND to_regclass(roka.warm_of(up."table")) IS NOT NULL
      ), have AS (SELECT name, says FROM roka.warm_keys(t.warm))
      SELECT h.name, NULL AS says FROM have h WHERE NOT EXISTS (SELECT FROM wanted w WHERE w.says = h.says)
      UNION ALL SELECT NULL, w.says FROM wanted w WHERE NOT EXISTS (SELECT FROM have h WHERE h.says = w.says)
    LOOP
      IF k.name IS NOT NULL THEN
        EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I', t.warm, k.name);
      ELSE
        EXECUTE format('ALTER TABLE %s ADD %s', t.warm, k.says);
      END IF;
    END LOOP;

    -- The numbers and ids of what is Roka's own are made by it: none is there twice.
    SELECT string_agg(format(
        'IF EXISTS (SELECT FROM %s AS c WHERE %s) THEN RAISE unique_violation USING MESSAGE = %L, DETAIL = %L, CONSTRAINT = %L, SCHEMA = TG_TABLE_SCHEMA, TABLE = TG_TABLE_NAME; END IF;',
        side, roka.warm_same(i.index), format('duplicate key value violates unique constraint "%s"', i.name),
        (SELECT format('Key (%s)=(something old) already exists.', string_agg(pg_get_indexdef(x.indexrelid, n, false), ', ' ORDER BY n))
          FROM pg_index x, generate_series(1, x.indnkeyatts) AS n WHERE x.indexrelid = i.index), i.name), E'\n  ')
      INTO body FROM roka.warm_indexes(t.hot::text) i, unnest(ARRAY[t.warm, roka.cold_of(t.name)]) AS side
      WHERE to_regclass(side) IS NOT NULL AND i.one AND NOT (t.name LIKE 'roka%' AND i.tail = 'USING btree (id)');
    PERFORM roka.warm_watch(t.name, 'there once', 'INSERT OR UPDATE', body);
  END LOOP;

  FOR t IN
    SELECT "table" AS name FROM roka.warm_link WHERE to_regclass("table") IS NOT NULL UNION SELECT onto FROM roka.cold_targets() ORDER BY 1
  LOOP
    SELECT string_agg(format(
        'IF EXISTS (SELECT FROM %s AS c WHERE (%s) = (%s)) THEN RAISE foreign_key_violation USING MESSAGE = %L, CONSTRAINT = %L, SCHEMA = TG_TABLE_SCHEMA, TABLE = TG_TABLE_NAME; END IF;',
        roka.warm_of(c.name), (SELECT string_agg(format('c.%I', o), ', ') FROM unnest(h.own) o), (SELECT string_agg(format('OLD.%I', o), ', ') FROM unnest(h.theirs) o),
        format('something old still points to it: %s', c.name), h.name), E'\n  ')
      INTO body
      FROM (SELECT DISTINCT "table" AS name FROM roka.warm_link WHERE to_regclass(roka.warm_of("table")) IS NOT NULL) c, roka.warm_keys(c.name) h
      WHERE h.target = t.name AND NOT EXISTS (
        SELECT FROM roka.warm_link l JOIN roka.warm_link up ON up.kind = l.kind AND up.nth = l.under
        WHERE l."table" = c.name AND l.among IS NULL AND h.own = ARRAY[l.via] AND up."table" = t.name);
    SELECT nullif(concat_ws(E'\n  ', body, string_agg(format(
        'IF EXISTS (SELECT FROM roka_cold.point AS p WHERE (p."table", p.columns, p.key) = (%L, %L, ROW(%s)::text)) THEN RAISE foreign_key_violation USING MESSAGE = %L, SCHEMA = TG_TABLE_SCHEMA, TABLE = TG_TABLE_NAME; END IF;',
        t.name, h.theirs, (SELECT string_agg(format('OLD.%I', o), ', ') FROM unnest(h.theirs) o), 'something old still points to it'), E'\n  ')), '')
      INTO body FROM roka.cold_targets() h WHERE h.onto = t.name;
    PERFORM roka.warm_watch(t.name, 'pointed to', 'DELETE', body);
  END LOOP;
END $$;

-- What the program says is put aside, with what goes along: written by `migrate`. What is no longer said and has old rows stays, not live.
CREATE OR REPLACE FUNCTION roka.warm_say(p_links jsonb) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  DELETE FROM roka.warm_link l
    WHERE l.kind IN (SELECT kind FROM jsonb_populate_recordset(NULL::roka.warm_link, p_links))
       OR to_regclass(l."table") IS NULL OR to_regclass(roka.warm_of(l."table")) IS NULL;
  UPDATE roka.warm_link SET live = false;
  INSERT INTO roka.warm_link (kind, nth, "table", under, via, among, moment, cold, usual, by)
    SELECT kind, nth, "table", under, via, among, moment, cold, usual, by FROM jsonb_populate_recordset(NULL::roka.warm_link, p_links);
  PERFORM roka.warm_fit();
END $$;

-- Makes the warm tables of a kind that are not there; whether it made any.
CREATE OR REPLACE FUNCTION roka.warm_make(p_kind text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  t    text;
  who  record;
  made boolean := false;
BEGIN
  FOR t IN SELECT DISTINCT "table" FROM roka.warm_link WHERE kind = p_kind AND live AND to_regclass(roka.warm_of("table")) IS NULL ORDER BY 1 LOOP
    IF length(t) > 50 THEN
      RAISE EXCEPTION 'its name is too long to have a warm table: %', t;
    END IF;
    EXECUTE format('CREATE TABLE %s (roka_warm_since timestamptz NOT NULL, roka_cold_block bigint) INHERITS (%s)', roka.warm_of(t), to_regclass(t));
    FOR who IN SELECT DISTINCT a.grantee::regrole AS named FROM pg_class c, aclexplode(c.relacl) a
      WHERE c.oid = to_regclass(roka.warm_of(t)) AND a.grantee NOT IN (0, c.relowner)
    LOOP
      EXECUTE format('REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON %s FROM %s', roka.warm_of(t), who.named);
    END LOOP;
    EXECUTE format('CREATE TRIGGER roka_warm_is_kept BEFORE INSERT OR UPDATE OR DELETE ON %s FOR EACH ROW EXECUTE FUNCTION roka.warm_is_kept()', roka.warm_of(t));
    made := true;
  END LOOP;
  IF made THEN
    PERFORM roka.warm_fit();
  END IF;
  RETURN made;
END $$;

-- Takes the warm tables away once nothing is in them; whether it did.
CREATE OR REPLACE FUNCTION roka.warm_unmake() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  t     record;
  still boolean;
BEGIN
  IF EXISTS (SELECT FROM roka_cold.block) THEN
    RETURN false;
  END IF;
  FOR t IN SELECT c.oid::regclass AS warm FROM pg_class c WHERE c.relnamespace = 'roka_warm'::regnamespace AND c.relkind = 'r' ORDER BY 1 LOOP
    EXECUTE format('LOCK TABLE %s', t.warm);
    EXECUTE format('SELECT EXISTS (SELECT FROM %s)', t.warm) INTO still;
    IF still THEN
      RETURN false;
    END IF;
  END LOOP;
  FOR t IN SELECT c.oid::regclass AS warm FROM pg_class c WHERE c.relnamespace = 'roka_warm'::regnamespace AND c.relkind = 'r' LOOP
    EXECUTE format('DROP TABLE %s CASCADE', t.warm);
  END LOOP;
  FOR t IN SELECT DISTINCT roka.cold_of("table") AS cold FROM roka.warm_link WHERE to_regclass(roka.cold_of("table")) IS NOT NULL LOOP
    EXECUTE format('DROP TABLE %s', t.cold);
  END LOOP;
  DELETE FROM roka_cold.point;
  DELETE FROM roka_cold.stays;
  FOR t IN SELECT g.tgrelid::regclass::text AS name FROM pg_trigger g WHERE g.tgname LIKE 'roka_warm %' LOOP
    PERFORM roka.warm_watch(t.name, 'there once', '', NULL);
    PERFORM roka.warm_watch(t.name, 'pointed to', '', NULL);
  END LOOP;
  DELETE FROM roka.warm_link WHERE NOT live;
  DELETE FROM roka.warm_brought_back;
  RETURN true;
END $$;

-- What is old and has to come back before these do, for they point to it.
CREATE OR REPLACE FUNCTION roka.warm_needed(p_kind text, p_ids uuid[]) RETURNS TABLE (needed_kind text, id uuid)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l     roka.warm_link;
  m     roka.warm_link;
  t     roka.warm_link;
  k     record;
  sets  jsonb := jsonb_build_object('0', to_jsonb(p_ids));
  found uuid[];
  side  text;
BEGIN
  FOR l IN SELECT * FROM roka.warm_link c WHERE c.kind = p_kind ORDER BY c.nth LOOP
    CONTINUE WHEN to_regclass(roka.warm_of(l."table")) IS NULL;
    IF l.nth > 0 AND EXISTS (SELECT FROM roka.warm_link c WHERE c.kind = p_kind AND c.under = l.nth) THEN
      EXECUTE format('SELECT ARRAY(SELECT t.id FROM %s AS t WHERE %s)', roka.warm_of(l."table"), roka.warm_which(l, 't')) INTO found USING sets;
      sets := sets || jsonb_build_object(l.nth::text, to_jsonb(found));
    END IF;
    FOR k IN SELECT * FROM roka.warm_keys(l."table") h WHERE h.target IS NOT NULL LOOP
      FOR t IN SELECT * FROM roka.warm_link c WHERE c."table" = k.target LOOP
        CONTINUE WHEN t.kind = p_kind AND t.nth = l.under AND k.own = ARRAY[l.via];
        FOREACH side IN ARRAY ARRAY[roka.warm_of(t."table")] || CASE t.nth WHEN 0 THEN ARRAY[roka.cold_of(t."table")] END LOOP
          CONTINUE WHEN to_regclass(side) IS NULL;
          EXECUTE format('SELECT ARRAY(SELECT DISTINCT o.%I FROM %s AS o JOIN %s AS t ON (%s) = (%s) WHERE %s%s)',
            coalesce(t.via, 'id'), side, roka.warm_of(l."table"),
            (SELECT string_agg(format('o.%I', c), ', ') FROM unnest(k.theirs) c), (SELECT string_agg(format('t.%I', c), ', ') FROM unnest(k.own) c),
            roka.warm_which(l, 't'), CASE WHEN t.among IS NULL THEN '' ELSE format(' AND o.%I = %L', t.among[1], t.among[2]) END) INTO found USING sets;
          m := t;
          WHILE m.under > 0 LOOP
            SELECT * INTO m FROM roka.warm_link c WHERE c.kind = t.kind AND c.nth = m.under;
            EXECUTE format('SELECT ARRAY(SELECT DISTINCT o.%I FROM %s AS o WHERE o.id = ANY ($1))', m.via, roka.warm_of(m."table")) INTO found USING found;
          END LOOP;
          RETURN QUERY SELECT t.kind, u FROM unnest(found) u WHERE NOT (t.kind = p_kind AND u = ANY (p_ids));
        END LOOP;
      END LOOP;
    END LOOP;
  END LOOP;
END $$;

-- Whether anything of a kind is old: put aside, and pressed.
CREATE FUNCTION roka.old_there(p_kind text, OUT warm boolean, OUT cold boolean)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l roka.warm_link;
BEGIN
  SELECT * INTO l FROM roka.warm_link c WHERE c.kind = p_kind AND c.nth = 0;
  warm := false;
  cold := EXISTS (SELECT FROM roka_cold.block b WHERE b.kind = p_kind);
  IF to_regclass(roka.warm_of(l."table")) IS NOT NULL THEN
    EXECUTE format('SELECT EXISTS (SELECT FROM %s%s)', roka.warm_of(l."table"), CASE WHEN l.among IS NULL THEN '' ELSE format(' WHERE %I = %L', l.among[1], l.among[2]) END) INTO warm;
  END IF;
END $$;

CREATE OR REPLACE FUNCTION roka.warm_since(p_table text, p_id uuid) RETURNS timestamptz
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  since timestamptz;
BEGIN
  IF to_regclass(roka.warm_of(p_table)) IS NOT NULL THEN
    EXECUTE format('SELECT roka_warm_since FROM %s WHERE id = $1', roka.warm_of(p_table)) INTO since USING p_id;
  END IF;
  IF since IS NULL AND to_regclass(roka.cold_of(p_table)) IS NOT NULL THEN
    EXECUTE format('SELECT b.at FROM %s AS s JOIN roka_cold.block AS b ON b.id = s.roka_block WHERE s.id = $1', roka.cold_of(p_table)) INTO since USING p_id;
  END IF;
  RETURN since;
END $$;

CREATE OR REPLACE FUNCTION roka.rebase_xids(p_most integer) RETURNS bigint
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
  PERFORM set_config('roka.removing', 'yes', true), set_config('roka.old', 'forgets', true);
  WITH these AS (SELECT id FROM roka.audit WHERE op IS NOT NULL AND xid > '0'::xid8 ORDER BY xid, id LIMIT p_most)
  UPDATE roka.audit a SET xid = '0'::xid8 FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS n = ROW_COUNT;
  UPDATE roka_cold.block SET rebased = true, edition = edition + 1 WHERE kind = 'audit' AND NOT rebased;
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  RETURN n;
END $$;

CREATE TRIGGER roka_cold_is_kept BEFORE INSERT OR UPDATE OR DELETE ON roka_cold.block FOR EACH ROW EXECUTE FUNCTION roka.warm_is_kept();

-- What tables point to that may be pressed, but for a record that is pressed with them.
CREATE FUNCTION roka.cold_targets() RETURNS TABLE (onto text, theirs text[])
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT DISTINCT h.onto, h.theirs FROM roka.warm_link l, LATERAL roka.warm_keys(l."table") h
  WHERE l.cold AND to_regclass(roka.warm_of(l."table")) IS NOT NULL AND h.own IS DISTINCT FROM ARRAY[l.via] AND to_regclass(h.onto) <> to_regclass(l."table")
$$;

CREATE FUNCTION roka.cold_columns(p_table text) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT string_agg(quote_ident(attname), ', ' ORDER BY attnum) FROM pg_attribute
  WHERE attrelid = to_regclass(p_table) AND attnum > 0 AND NOT attisdropped
$$;

-- What stays in the table of a record that is pressed: its id, and what no two may have.
CREATE FUNCTION roka.cold_stays(p_table text) RETURNS TABLE (name text, type text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) || CASE WHEN a.attcollation <> t.typcollation THEN ' COLLATE ' || a.attcollation::regcollation::text ELSE '' END
  FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid
  WHERE a.attrelid = to_regclass(p_table) AND a.attnum > 0 AND NOT a.attisdropped AND (
    a.attname = 'id' OR EXISTS (SELECT FROM roka.warm_link l WHERE l."table" = p_table AND l.nth = 0 AND l.among[1] = a.attname)
    OR EXISTS (SELECT FROM pg_index x WHERE x.indrelid = a.attrelid AND x.indisunique AND (a.attnum = ANY (x.indkey) OR EXISTS (
      SELECT FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = x.indexrelid AND d.refclassid = 'pg_class'::regclass AND d.refobjid = a.attrelid AND d.refobjsubid = a.attnum))))
  ORDER BY a.attnum
$$;

-- What cannot be pressed as the program says it is, and why: by table.
CREATE FUNCTION roka.cold_wrong() RETURNS TABLE (named text, why text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT DISTINCT l."table", format('something else has to be there once in it, without its record: %s', i.name)
  FROM roka.warm_link l, LATERAL roka.warm_indexes(l."table") i JOIN pg_index x ON x.indexrelid = i.index
  WHERE l.cold AND l.nth > 0 AND i.one AND i.tail <> 'USING btree (id)' AND NOT EXISTS (
    SELECT FROM unnest(x.indkey) AS u(n) JOIN pg_attribute a ON a.attrelid = x.indrelid AND a.attnum = u.n WHERE a.attname = l.via)
  UNION ALL
  SELECT DISTINCT l."table", format('%s points to its rows', c.oid::regclass)
  FROM roka.warm_link l JOIN pg_constraint f ON f.contype = 'f' AND f.confrelid = to_regclass(l."table") JOIN pg_class c ON c.oid = f.conrelid
  WHERE l.cold AND l.nth > 0 AND c.relnamespace <> 'roka_warm'::regnamespace AND f.conrelid <> f.confrelid AND NOT EXISTS (
    SELECT FROM roka.warm_link o WHERE o.kind = l.kind AND o.under = l.nth AND o.cold AND to_regclass(o."table") = c.oid)
$$;

-- How a table looks now; none where there is none.
CREATE FUNCTION roka.cold_shape(p_table text, OUT columns jsonb, OUT made jsonb, OUT fills jsonb, OUT needs text[])
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT jsonb_agg(jsonb_build_array(a.attname, format_type(a.atttypid, a.atttypmod), a.attnum) ORDER BY a.attnum),
    coalesce(jsonb_object_agg(a.attname, pg_get_expr(d.adbin, d.adrelid)) FILTER (WHERE a.attgenerated <> ''), '{}'),
    -- What the rows that were there became in a column that was added.
    coalesce(jsonb_object_agg(a.attname, quote_literal((a.attmissingval::text::text[])[1])) FILTER (WHERE a.atthasmissing), '{}'),
    -- What they became there is not to be seen: it was worked out for each of them, or has to be something.
    coalesce(array_agg(a.attname::text) FILTER (WHERE NOT a.atthasmissing AND a.attgenerated = '' AND (a.atthasdef OR a.attnotnull)), '{}')
  FROM pg_attribute a LEFT JOIN pg_attrdef d ON (d.adrelid, d.adnum) = (a.attrelid, a.attnum)
  WHERE a.attrelid = to_regclass(p_table) AND a.attnum > 0 AND NOT a.attisdropped
$$;

-- Said in a migration that gives a column of a table that is pressed another type, or changes what stands in its rows: what the columns
-- become of a row as it was, `old`: `SELECT roka.pressed_becomes('shop.orders', '{"cents": "(old.price * 100)::bigint"}')`; `{}` where
-- the pressed rows stay as they are.
CREATE FUNCTION roka.pressed_becomes(p_table text, p_becomes jsonb) RETURNS void
LANGUAGE sql SET search_path = pg_catalog, pg_temp AS $$
  INSERT INTO roka_cold.told ("table", becomes) VALUES (p_table, p_becomes)
    ON CONFLICT ("table") DO UPDATE SET becomes = told.becomes || excluded.becomes
$$;

-- Makes what is needed for a kind to be pressed; whether anything of it lacked.
CREATE FUNCTION roka.cold_make(p_kind text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  l   roka.warm_link;
  who record;
BEGIN
  INSERT INTO roka_cold.shape ("table", edition, columns, made) SELECT DISTINCT c."table", 1, s.columns, s.made
    FROM roka.warm_link c, LATERAL roka.cold_shape(c."table") s
    WHERE c.kind = p_kind AND c.live AND c.cold AND NOT EXISTS (SELECT FROM roka_cold.shape o WHERE o."table" = c."table");
  SELECT * INTO l FROM roka.warm_link c WHERE c.kind = p_kind AND c.nth = 0 AND c.live;
  IF NOT FOUND OR NOT l.cold OR l."by" IS NOT NULL OR to_regclass(roka.cold_of(l."table")) IS NOT NULL THEN
    RETURN false;
  END IF;
  EXECUTE format('CREATE TABLE %s (%s, roka_moment timestamptz, roka_block bigint NOT NULL)', roka.cold_of(l."table"),
    (SELECT string_agg(format('%I %s', s.name, s.type), ', ') FROM roka.cold_stays(l."table") s));
  FOR who IN SELECT DISTINCT a.grantee::regrole AS named FROM pg_class c, aclexplode(c.relacl) a
    WHERE c.oid = to_regclass(roka.cold_of(l."table")) AND a.grantee NOT IN (0, c.relowner)
  LOOP
    EXECUTE format('REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON %s FROM %s', roka.cold_of(l."table"), who.named);
  END LOOP;
  EXECUTE format('CREATE TRIGGER roka_cold_is_kept BEFORE INSERT OR UPDATE OR DELETE ON %s FOR EACH ROW EXECUTE FUNCTION roka.warm_is_kept()', roka.cold_of(l."table"));
  PERFORM roka.warm_fit();
  RETURN true;
END $$;

-- The tables of a kind that are pressed, and the ids of those their rows belong to, by the number of their link.
CREATE FUNCTION roka.cold_links(p_kind text) RETURNS SETOF roka.warm_link
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT * FROM roka.warm_link l WHERE l.kind = p_kind AND l.cold AND to_regclass(roka.warm_of(l."table")) IS NOT NULL ORDER BY l.nth
$$;
CREATE FUNCTION roka.cold_sets(p_kind text, p_ids uuid[]) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l     roka.warm_link;
  sets  jsonb := jsonb_build_object('0', to_jsonb(p_ids));
  found uuid[];
BEGIN
  FOR l IN SELECT * FROM roka.cold_links(p_kind) LOOP
    CONTINUE WHEN l.nth = 0 OR NOT EXISTS (SELECT FROM roka.cold_links(p_kind) c WHERE c.under = l.nth);
    EXECUTE format('SELECT ARRAY(SELECT t.id FROM %s AS t WHERE %s)', roka.warm_of(l."table"), roka.warm_which(l, 't')) INTO found USING sets;
    sets := sets || jsonb_build_object(l.nth::text, to_jsonb(found));
  END LOOP;
  RETURN sets;
END $$;

-- The next to be pressed that were done with before this: at most so many of the oldest, those together that are looked for together.
CREATE FUNCTION roka.cold_due(p_kind text, p_before timestamptz, p_most integer) RETURNS TABLE (id uuid, moment timestamptz)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l roka.warm_link;
BEGIN
  SELECT * INTO l FROM roka.warm_link c WHERE c.kind = p_kind AND c.nth = 0 AND c.live;
  IF NOT FOUND OR to_regclass(roka.warm_of(l."table")) IS NULL OR NOT EXISTS (SELECT FROM roka.cold_links(p_kind)) THEN
    RETURN;
  END IF;
  RETURN QUERY EXECUTE format('SELECT o.id, o.moment FROM (SELECT t.id, t.%1$I::timestamptz AS moment, t.%2$I AS near FROM %3$s AS t
      WHERE t.%1$I < $1 AND t.roka_cold_block IS NULL%4$s AND NOT EXISTS (SELECT FROM roka_cold.stays s WHERE (s.kind, s.id) = ($2, t.id)) ORDER BY t.%1$I LIMIT $3) o
      ORDER BY o.near, o.id', l.moment, coalesce(l."by", l.usual, l.moment), roka.warm_of(l."table"),
    CASE WHEN l.among IS NULL THEN '' ELSE format(' AND t.%I = %L', l.among[1], l.among[2]) END) USING p_before, p_kind, p_most;
END $$;

-- The rows of these with all that is theirs, table by table in the order of the links.
CREATE FUNCTION roka.cold_rows(p_kind text, p_ids uuid[]) RETURNS TABLE (nth integer, says text)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l    roka.warm_link;
  sets jsonb := roka.cold_sets(p_kind, p_ids);
BEGIN
  FOR l IN SELECT * FROM roka.cold_links(p_kind) LOOP
    RETURN QUERY EXECUTE format('SELECT %s, row_to_json(r)::text FROM (SELECT %s FROM %s AS t WHERE %s ORDER BY array_position(ARRAY(SELECT jsonb_array_elements_text($1->%L)::uuid), t.%I)) r',
      l.nth, roka.cold_columns(l."table"), roka.warm_of(l."table"), roka.warm_which(l, 't'), coalesce(l.under, 0)::text, coalesce(l.via, 'id')) USING sets;
  END LOOP;
END $$;

-- Whether these rows, an array of JSON for each link by its number from one on, are those of the records, whole and no others.
CREATE FUNCTION roka.cold_alike(p_kind text, p_ids uuid[], p_rows text[]) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l      roka.warm_link;
  sets   jsonb := roka.cold_sets(p_kind, p_ids);
  unlike boolean;
BEGIN
  FOR l IN SELECT * FROM roka.cold_links(p_kind) LOOP
    EXECUTE format('WITH was AS MATERIALIZED (SELECT ROW(%1$s)::text AS r FROM %2$s AS t WHERE %3$s),
        came AS MATERIALIZED (SELECT ROW(%1$s)::text AS r FROM json_populate_recordset(NULL::%4$s, $2::json) AS t)
      SELECT EXISTS (SELECT r FROM was EXCEPT ALL SELECT r FROM came) OR EXISTS (SELECT r FROM came EXCEPT ALL SELECT r FROM was)',
      roka.cold_columns(l."table"), roka.warm_of(l."table"), roka.warm_which(l, 't'), to_regclass(l."table")) INTO unlike USING sets, coalesce(p_rows[l.nth + 1], '[]');
    IF unlike THEN
      RETURN false;
    END IF;
  END LOOP;
  RETURN true;
END $$;

CREATE FUNCTION roka.cold_put(p_kind text, p_batch bigint, p_records integer, p_rows integer, p_first uuid, p_last uuid, p_low uuid, p_high uuid,
  p_names bytea, p_keys text[], p_shapes jsonb, p_size integer, p_sum bytea, p_body bytea, p_at timestamptz) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  made bigint;
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  INSERT INTO roka_cold.block (kind, batch, records, rows, first, last, low, high, names, keys, shapes, size, sum, body, at)
    VALUES (p_kind, p_batch, p_records, p_rows, p_first, p_last, p_low, p_high, p_names, p_keys, p_shapes, p_size, p_sum, p_body, p_at) RETURNING id INTO made;
  PERFORM set_config('roka.old', '', true);
  RETURN made;
END $$;

-- Writes beside a block of when what is in it is: by these rows of the records in it.
CREATE FUNCTION roka.cold_dated(p_block bigint, p_from text, p_with anyelement) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  h roka.warm_link;
BEGIN
  SELECT c.* INTO STRICT h FROM roka.warm_link c JOIN roka_cold.block b ON b.kind = c.kind AND b.id = p_block WHERE c.nth = 0;
  EXECUTE format('UPDATE roka_cold.block SET (since, until, dates) = (SELECT min(t.%1$I)::timestamptz, coalesce(max(t.%1$I)::timestamptz, max(t.%4$I)::timestamptz), jsonb_build_object(%2$s) FROM %3$s) WHERE id = $1',
    coalesce(h.usual, h.moment),
    (SELECT string_agg(format('%L, jsonb_build_array(min(t.%I), max(t.%I))', attname, attname, attname), ', ') FROM pg_attribute
      WHERE attrelid = to_regclass(h."table") AND attnum > 0 AND NOT attisdropped AND atttypid IN ('date'::regtype, 'timestamptz'::regtype, 'timestamp'::regtype, 'xid8'::regtype)),
    p_from, h.moment) USING p_block, p_with;
END $$;

-- The one way from the warm side into a block that was written before in the same transaction: `p_rows` are what is in it, as it was
-- read back. False, and nothing done, where that is not what is there.
CREATE FUNCTION roka.cold_press(p_block bigint, p_ids uuid[], p_rows text[]) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  b      roka_cold.block;
  h      roka.warm_link;
  l      roka.warm_link;
  k      record;
  sets   jsonb;
  stays  text;
  takes  text;
  counts text;
  n      bigint;
BEGIN
  SELECT * INTO STRICT b FROM roka_cold.block WHERE id = p_block;
  SELECT * INTO STRICT h FROM roka.warm_link c WHERE c.kind = b.kind AND c.nth = 0;
  IF NOT roka.cold_alike(b.kind, p_ids, p_rows) THEN
    RETURN false;
  END IF;
  sets := roka.cold_sets(b.kind, p_ids);
  -- Rows of one table that point to each other go together, or not at all.
  FOR l IN SELECT * FROM roka.cold_links(b.kind) LOOP
    FOR k IN SELECT * FROM roka.warm_keys(l."table") f WHERE to_regclass(f.onto) = to_regclass(l."table") LOOP
      EXECUTE format('SELECT (SELECT count(*) FROM %1$s AS t JOIN %1$s AS o ON (%2$s) = (%3$s) WHERE %4$s AND NOT (%5$s)) + (SELECT count(*) FROM %1$s AS t JOIN %1$s AS o ON (%2$s) = (%3$s) WHERE %5$s AND NOT (%4$s))', l."table",
        (SELECT string_agg(format('t.%I', c), ', ') FROM unnest(k.own) c), (SELECT string_agg(format('o.%I', c), ', ') FROM unnest(k.theirs) c),
        roka.warm_which(l, 't'), roka.warm_which(l, 'o')) INTO n USING sets;
      IF n > 0 THEN
        RETURN false;
      END IF;
    END LOOP;
  END LOOP;
  PERFORM set_config('roka.old', 'moves', true);

  PERFORM roka.cold_dated(p_block, format('%s AS t WHERE t.id = ANY ($2)', roka.warm_of(h."table")), p_ids);

  FOR l IN SELECT * FROM roka.cold_links(b.kind) LOOP
    FOR k IN SELECT * FROM roka.warm_keys(l."table") f WHERE f.own IS DISTINCT FROM ARRAY[l.via] AND to_regclass(f.onto) <> to_regclass(l."table") LOOP
      EXECUTE format('SELECT FROM %s AS o WHERE (%s) IN (SELECT %s FROM %s AS t WHERE %s) ORDER BY o.ctid FOR KEY SHARE', k.onto,
        (SELECT string_agg(format('o.%I', c), ', ') FROM unnest(k.theirs) c), (SELECT string_agg(format('t.%I', c), ', ') FROM unnest(k.own) c),
        roka.warm_of(l."table"), roka.warm_which(l, 't')) USING sets;
      EXECUTE format('INSERT INTO roka_cold.point ("table", columns, key) SELECT DISTINCT %L, %L::text[], ROW(%s)::text FROM %s AS t WHERE %s AND %s ON CONFLICT DO NOTHING', k.onto, k.theirs,
        (SELECT string_agg(format('t.%I', c), ', ') FROM unnest(k.own) c), roka.warm_of(l."table"), roka.warm_which(l, 't'),
        (SELECT string_agg(format('t.%I IS NOT NULL', c), ' AND ') FROM unnest(k.own) c)) USING sets;
    END LOOP;
  END LOOP;

  IF h.cold AND h."by" IS NULL THEN
    SELECT string_agg(quote_ident(s.name), ', ') INTO stays FROM roka.cold_stays(h."table") s;
    EXECUTE format('INSERT INTO %s (%s, roka_moment, roka_block) SELECT %s, t.%I, $2 FROM %s AS t WHERE t.id = ANY ($1)', roka.cold_of(h."table"), stays, stays, h.moment, roka.warm_of(h."table"))
      USING p_ids, p_block;
  ELSIF h."by" IS NULL THEN
    EXECUTE format('UPDATE %s SET roka_cold_block = $2 WHERE id = ANY ($1)', roka.warm_of(h."table")) USING p_ids, p_block;
  END IF;

  SELECT string_agg(format('w%s AS (DELETE FROM %s AS t WHERE %s RETURNING 1)', c.nth, roka.warm_of(c."table"), roka.warm_which(c, 't')), ', '),
      string_agg(format('(SELECT count(*) FROM w%s)', c.nth), ' + ')
    INTO takes, counts FROM roka.cold_links(b.kind) c;
  EXECUTE format('WITH %s SELECT %s WHERE $1 IS NOT NULL', takes, counts) INTO n USING sets;
  IF n <> b.rows THEN
    RAISE EXCEPTION 'not as many were taken away as are in the block: % and %', n, b.rows;
  END IF;
  PERFORM set_config('roka.old', '', true);
  RETURN true;
END $$;

-- The one way out of a block, to the warm side: these of it, `p_rows` as in `cold_press`. What is left in it goes on to count; a block of
-- which nothing does is taken away.
CREATE FUNCTION roka.cold_back(p_block bigint, p_ids uuid[], p_rows text[], p_at timestamptz) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  b      roka_cold.block;
  h      roka.warm_link;
  puts   text;
  counts text;
  n      bigint;
BEGIN
  SELECT * INTO STRICT b FROM roka_cold.block WHERE id = p_block FOR UPDATE;
  SELECT * INTO STRICT h FROM roka.warm_link c WHERE c.kind = b.kind AND c.nth = 0;
  IF EXISTS (SELECT FROM roka_cold.void v WHERE v.block = p_block AND v.id = ANY (p_ids)) THEN
    RAISE EXCEPTION 'it came out of this block before: %', p_block;
  END IF;
  PERFORM set_config('roka.old', 'moves', true);
  SELECT string_agg(format('w%1$s AS (INSERT INTO %2$s (%3$s, roka_warm_since) OVERRIDING SYSTEM VALUE SELECT %3$s, $2 FROM json_populate_recordset(NULL::%4$s, $1[%5$s]::json) RETURNING 1)',
        c.nth, roka.warm_of(c."table"), roka.warm_columns(c."table"), to_regclass(c."table"), c.nth + 1), ', '),
      string_agg(format('(SELECT count(*) FROM w%s)', c.nth), ' + ')
    INTO puts, counts FROM roka.cold_links(b.kind) c;
  EXECUTE format('WITH %s SELECT %s WHERE $1 IS NOT NULL', puts, counts) INTO n USING p_rows, p_at;
  IF h.cold AND h."by" IS NULL THEN
    EXECUTE format('DELETE FROM %s WHERE id = ANY ($1) AND roka_block = $2', roka.cold_of(h."table")) USING p_ids, p_block;
  ELSIF h."by" IS NULL THEN
    EXECUTE format('UPDATE %s SET roka_cold_block = NULL WHERE id = ANY ($1) AND roka_cold_block = $2', roka.warm_of(h."table")) USING p_ids, p_block;
  END IF;
  INSERT INTO roka_cold.void (block, id) SELECT p_block, u FROM unnest(p_ids) u;
  IF cardinality(p_ids) = 0 OR (SELECT count(*) FROM roka_cold.void v WHERE v.block = p_block) >= b.records THEN
    DELETE FROM roka_cold.block WHERE id = p_block;
  END IF;
  PERFORM set_config('roka.old', '', true);
  RETURN n;
END $$;

-- A block written anew, as it was read back: with what somebody who went left in it, or what older keys sealed, or older columns, put
-- right, and without what does not count any more. False, and nothing done, where it was written anew by another meanwhile. `p_heads` are
-- the records in it, where their own rows are.
CREATE FUNCTION roka.cold_anew(p_block bigint, p_edition integer, p_records integer, p_rows integer, p_first uuid, p_last uuid, p_low uuid, p_high uuid,
  p_names bytea, p_keys text[], p_shapes jsonb, p_size integer, p_sum bytea, p_body bytea, p_heads text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  b roka_cold.block;
  h roka.warm_link;
BEGIN
  SELECT * INTO b FROM roka_cold.block WHERE id = p_block FOR UPDATE;
  IF NOT FOUND OR b.edition <> p_edition THEN
    RETURN false;
  END IF;
  SELECT * INTO STRICT h FROM roka.warm_link c WHERE c.kind = b.kind AND c.nth = 0;
  PERFORM set_config('roka.old', 'moves', true);
  DELETE FROM roka_cold.void WHERE block = p_block;
  IF p_records = 0 THEN
    DELETE FROM roka_cold.block WHERE id = p_block;
  ELSE
    UPDATE roka_cold.block SET edition = edition + 1, records = p_records, rows = p_rows, first = p_first, last = p_last, low = p_low, high = p_high,
      names = p_names, keys = p_keys, shapes = p_shapes, size = p_size, sum = p_sum, body = p_body WHERE id = p_block;
    IF p_heads IS NOT NULL THEN
      PERFORM roka.cold_dated(p_block, format('json_populate_recordset(NULL::%s, $2::json) AS t', to_regclass(h."table")), p_heads);
    ELSE
      PERFORM roka.cold_dated(p_block, format('%s AS t WHERE t.roka_cold_block = $2', roka.warm_of(h."table")), p_block);
    END IF;
  END IF;
  PERFORM set_config('roka.old', '', true);
  RETURN true;
END $$;

-- Writes down what is to be done to the blocks of a kind for somebody who goes: from here on it is done to each that is read.
CREATE FUNCTION roka.cold_forget(p_what jsonb) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  INSERT INTO roka_cold.forget (account, kind, "table", his, sets, heads, still, names, at)
    SELECT DISTINCT ON (l.kind) f.account, l.kind, f."table", f.his, nullif(f.sets, 'null'), nullif(f.heads, 'null'), f.still, nullif(f.names, 'null'), f.at
    FROM jsonb_populate_record(NULL::roka_cold.forget, p_what) f JOIN roka.warm_link l ON l."table" = f."table" AND l.cold
    WHERE f.still IS NOT NULL OR EXISTS (SELECT FROM roka_cold.block b WHERE b.kind = l.kind)
$$;
-- It is done up to this block; none: to all there are, and it is over.
CREATE FUNCTION roka.cold_forgot(p_id bigint, p_done bigint, p_rows bigint, p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  f roka_cold.forget;
BEGIN
  UPDATE roka_cold.forget SET done = greatest(done, coalesce(p_done, done)), rows = rows + p_rows WHERE id = p_id RETURNING * INTO f;
  IF p_done IS NOT NULL OR NOT FOUND THEN
    RETURN;
  END IF;
  DELETE FROM roka_cold.forget WHERE id = p_id;
  IF f.rows > 0 THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', f.account, f.rows);
  END IF;
END $$;
-- How a table looked before is not needed any more once no block is written so.
CREATE FUNCTION roka.cold_shapes_unused() RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  n bigint;
BEGIN
  DELETE FROM roka_cold.shape s WHERE s.edition < (SELECT max(o.edition) FROM roka_cold.shape o WHERE o."table" = s."table")
    AND NOT EXISTS (SELECT FROM roka_cold.block b WHERE (b.shapes->>s."table")::integer <= s.edition);
  GET DIAGNOSTICS n = ROW_COUNT;
  RETURN n;
END $$;

-- What of these is not pressed, for what comes out of a block is not what went in.
CREATE FUNCTION roka.cold_stay(p_kind text, p_ids uuid[]) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  INSERT INTO roka_cold.stays (kind, id) SELECT p_kind, u FROM unnest(p_ids) u ON CONFLICT DO NOTHING
$$;

-- In which blocks these records of a table lie, each or what is under it.
CREATE FUNCTION roka.cold_where(p_table text, p_ids uuid[]) RETURNS TABLE (id uuid, block bigint)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  IF to_regclass(roka.cold_of(p_table)) IS NOT NULL THEN
    RETURN QUERY EXECUTE format('SELECT s.id, s.roka_block FROM %s AS s WHERE s.id = ANY ($1)', roka.cold_of(p_table)) USING p_ids;
  END IF;
  IF to_regclass(roka.warm_of(p_table)) IS NOT NULL THEN
    RETURN QUERY EXECUTE format('SELECT t.id, t.roka_cold_block FROM %s AS t WHERE t.id = ANY ($1) AND t.roka_cold_block IS NOT NULL', roka.warm_of(p_table)) USING p_ids;
  END IF;
END $$;

-- Those that are old of which some text no two may have is just this: an order by its number.
CREATE FUNCTION roka.old_called(p_table text, p_said text) RETURNS TABLE (id uuid)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  side text;
  c    record;
BEGIN
  FOREACH side IN ARRAY ARRAY[roka.warm_of(p_table), roka.cold_of(p_table)] LOOP
    CONTINUE WHEN to_regclass(side) IS NULL;
    FOR c IN SELECT DISTINCT a.attname AS name FROM pg_index x JOIN pg_attribute a ON a.attrelid = x.indrelid AND a.attnum = x.indkey[x.indnkeyatts - 1]
      WHERE x.indrelid = to_regclass(p_table) AND x.indisunique AND a.atttypid IN ('text'::regtype, 'varchar'::regtype)
    LOOP
      RETURN QUERY EXECUTE format('SELECT t.id FROM %s AS t WHERE t.%I = $1 LIMIT 100', side, c.name) USING p_said;
    END LOOP;
  END LOOP;
END $$;
