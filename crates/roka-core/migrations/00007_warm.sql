CREATE SCHEMA roka_warm;

CREATE TABLE roka.warm_link (
  kind    text NOT NULL,
  nth     integer NOT NULL,
  "table" text NOT NULL,
  under   integer,
  via     text,
  among   text[] CHECK (cardinality(among) = 2),
  moment  text,
  live    boolean NOT NULL DEFAULT true,
  PRIMARY KEY (kind, nth),
  CHECK ((nth = 0) = (under IS NULL) AND (nth = 0) = (via IS NULL) AND (nth = 0) = (moment IS NOT NULL) AND under < nth)
);

CREATE TABLE roka.warm_brought_back (
  kind      text NOT NULL,
  record_id uuid NOT NULL,
  at        timestamptz NOT NULL,
  PRIMARY KEY (kind, record_id)
);

CREATE TABLE roka.old_state (
  one         boolean PRIMARY KEY DEFAULT true CHECK (one),
  all_back_at timestamptz,
  all_back_by uuid,
  held        jsonb NOT NULL DEFAULT '{}',
  looked_at   timestamptz,
  files_away  boolean NOT NULL DEFAULT false, -- the second place of files did not answer the last time
  CHECK ((all_back_at IS NULL) = (all_back_by IS NULL))
);
INSERT INTO roka.old_state DEFAULT VALUES;

DROP FUNCTION roka.expire_audit(timestamptz, integer);

CREATE FUNCTION roka.warm_of(p_table text) RETURNS text IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql AS $$
  SELECT 'roka_warm.' || quote_ident(p_table)
$$;

CREATE FUNCTION roka.warm_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  says text := current_setting('roka.old', true);
BEGIN
  IF (says IN ('moves', 'migrates') AND pg_has_role(current_user, (SELECT relowner FROM pg_class WHERE oid = TG_RELID), 'USAGE'))
     OR (TG_OP <> 'INSERT' AND (says = 'forgets' OR pg_trigger_depth() > 1)) THEN
    RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
  END IF;
  RAISE EXCEPTION 'what is old is only looked at: %', TG_TABLE_NAME;
END $$;

-- What of an index or a foreign key is the same on both sides.
CREATE FUNCTION roka.warm_indexes(p_table text) RETURNS TABLE (index oid, name text, one boolean, tail text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT x.indexrelid, c.relname::text, x.indisunique,
    substr(pg_get_indexdef(x.indexrelid), length(format('CREATE %sINDEX %I ON %s ', CASE WHEN x.indisunique THEN 'UNIQUE ' ELSE '' END, c.relname, x.indrelid::regclass)) + 1)
  FROM pg_index x JOIN pg_class c ON c.oid = x.indexrelid
  WHERE x.indrelid = to_regclass(p_table) AND x.indisvalid AND NOT x.indisexclusion
$$;

CREATE FUNCTION roka.warm_keys(p_table text) RETURNS TABLE (name text, says text, own text[], target text, theirs text[])
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT k.conname::text, replace(pg_get_constraintdef(k.oid), ' NOT VALID', ''),
    ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY AS u(n, i) JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.n ORDER BY i),
    (SELECT l."table" FROM roka.warm_link l WHERE to_regclass(l."table") = k.confrelid LIMIT 1),
    ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY AS u(n, i) JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.n ORDER BY i)
  FROM pg_constraint k WHERE k.conrelid = to_regclass(p_table) AND k.contype = 'f'
$$;

-- Whether two rows would have the same in a unique index, of which one is read as `c` and the other is NEW.
CREATE FUNCTION roka.warm_same(p_index oid) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT string_agg(CASE WHEN x.indnullsnotdistinct
      THEN format('(%1$s = (SELECT %1$s FROM (SELECT (NEW).*) AS n) OR %1$s IS NULL AND (SELECT %1$s FROM (SELECT (NEW).*) AS n) IS NULL)', d.says)
      ELSE format('%1$s = (SELECT %1$s FROM (SELECT (NEW).*) AS n)', d.says) END, ' AND ' ORDER BY i)
    || CASE WHEN x.indpred IS NULL THEN '' ELSE format(' AND (%1$s) AND (SELECT %1$s FROM (SELECT (NEW).*) AS n)', pg_get_expr(x.indpred, x.indrelid)) END
  FROM pg_index x, generate_series(1, x.indnkeyatts) AS i, LATERAL (SELECT '(' || pg_get_indexdef(x.indexrelid, i, false) || ')' AS says) AS d
  WHERE x.indexrelid = p_index GROUP BY x.indexrelid, x.indpred, x.indrelid
$$;

-- Has the warm tables there are fit their hot ones: what a child table does not take over by itself.
CREATE FUNCTION roka.warm_fit() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  t     record;
  k     record;
  body  text;
  twice boolean;
BEGIN
  FOR t IN
    SELECT DISTINCT "table" AS name, to_regclass("table") AS hot, roka.warm_of("table") AS warm FROM roka.warm_link
    WHERE to_regclass("table") IS NOT NULL AND to_regclass(roka.warm_of("table")) IS NOT NULL ORDER BY 1
  LOOP
    FOR k IN
      WITH wanted AS (
        SELECT one, tail, index FROM roka.warm_indexes(t.hot::text)
        UNION ALL SELECT false, 'USING brin (roka_warm_since)', NULL
        UNION ALL SELECT DISTINCT false, format('USING btree (%I)', l.moment), NULL::oid FROM roka.warm_link l
          WHERE l."table" = t.name AND l.nth = 0
            AND NOT EXISTS (SELECT FROM roka.warm_indexes(t.hot::text) i WHERE i.tail = format('USING btree (%I)', l.moment))
      ), have AS (SELECT name, one, tail FROM roka.warm_indexes(t.warm))
      SELECT NULL AS name, w.one, w.tail, w.index FROM (SELECT DISTINCT ON (one, tail) * FROM wanted) w
        WHERE NOT EXISTS (SELECT FROM have h WHERE (h.one, h.tail) = (w.one, w.tail))
      UNION ALL SELECT h.name, h.one, h.tail, NULL FROM have h
        WHERE NOT EXISTS (SELECT FROM wanted w WHERE (h.one, h.tail) = (w.one, w.tail))
    LOOP
      IF k.name IS NOT NULL THEN
        EXECUTE format('DROP INDEX roka_warm.%I', k.name);
        CONTINUE;
      END IF;
      EXECUTE format('CREATE %sINDEX ON %s %s', CASE WHEN k.one THEN 'UNIQUE ' ELSE '' END, t.warm, k.tail);
      IF k.one THEN
        SELECT format('SELECT EXISTS (SELECT FROM (SELECT %1$s FROM ONLY %2$s%4$s) h (%5$s) JOIN (SELECT %1$s FROM %3$s%4$s) c (%5$s) USING (%5$s))',
            string_agg(pg_get_indexdef(k.index, i, false), ', ' ORDER BY i), t.hot, t.warm,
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
        t.warm, roka.warm_same(i.index), format('duplicate key value violates unique constraint "%s"', i.name),
        (SELECT format('Key (%s)=(something old) already exists.', string_agg(pg_get_indexdef(x.indexrelid, n, false), ', ' ORDER BY n))
          FROM pg_index x, generate_series(1, x.indnkeyatts) AS n WHERE x.indexrelid = i.index), i.name), E'\n  ')
      INTO body FROM roka.warm_indexes(t.hot::text) i WHERE i.one AND NOT (t.name LIKE 'roka%' AND i.tail = 'USING btree (id)');
    PERFORM roka.warm_watch(t.name, 'there once', 'INSERT OR UPDATE', body);
  END LOOP;

  FOR t IN SELECT DISTINCT "table" AS name FROM roka.warm_link WHERE to_regclass("table") IS NOT NULL ORDER BY 1 LOOP
    SELECT string_agg(format(
        'IF EXISTS (SELECT FROM %s AS c WHERE (%s) = (%s)) THEN RAISE foreign_key_violation USING MESSAGE = %L, CONSTRAINT = %L, SCHEMA = TG_TABLE_SCHEMA, TABLE = TG_TABLE_NAME; END IF;',
        roka.warm_of(c.name), (SELECT string_agg(format('c.%I', o), ', ') FROM unnest(h.own) o), (SELECT string_agg(format('OLD.%I', o), ', ') FROM unnest(h.theirs) o),
        format('something old still points to it: %s', c.name), h.name), E'\n  ')
      INTO body
      FROM (SELECT DISTINCT "table" AS name FROM roka.warm_link WHERE to_regclass(roka.warm_of("table")) IS NOT NULL) c, roka.warm_keys(c.name) h
      WHERE h.target = t.name AND NOT EXISTS (
        SELECT FROM roka.warm_link l JOIN roka.warm_link up ON up.kind = l.kind AND up.nth = l.under
        WHERE l."table" = c.name AND l.among IS NULL AND h.own = ARRAY[l.via] AND up."table" = t.name);
    PERFORM roka.warm_watch(t.name, 'pointed to', 'DELETE', body);
  END LOOP;
END $$;

CREATE FUNCTION roka.warm_watch(p_table text, p_what text, p_when text, p_body text) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  does  text := 'roka_warm.' || quote_ident(p_table || ' ' || p_what);
  named text := 'roka_warm ' || p_what;
  there boolean := EXISTS (SELECT FROM pg_trigger WHERE tgrelid = to_regclass(p_table) AND tgname = named);
BEGIN
  IF p_body IS NULL THEN
    IF there THEN
      EXECUTE format('DROP TRIGGER %I ON %s', named, to_regclass(p_table));
      EXECUTE format('DROP FUNCTION %s()', does);
    END IF;
    RETURN;
  END IF;
  EXECUTE format(
    'CREATE OR REPLACE FUNCTION %s() RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $body$
BEGIN
  IF current_setting(''roka.old'', true) IN (''moves'', ''migrates'') THEN RETURN NULL; END IF;
  %s
  RETURN NULL;
END $body$', does, p_body);
  IF NOT there THEN
    EXECUTE format('CREATE TRIGGER %I AFTER %s ON %s FOR EACH ROW EXECUTE FUNCTION %s()', named, p_when, to_regclass(p_table), does);
  END IF;
END $$;

-- What the program says is put aside, with what goes along: written by `migrate`. What is no longer said and has old rows stays, not live.
CREATE FUNCTION roka.warm_say(p_links jsonb) RETURNS void
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  DELETE FROM roka.warm_link l
    WHERE l.kind IN (SELECT kind FROM jsonb_populate_recordset(NULL::roka.warm_link, p_links))
       OR to_regclass(l."table") IS NULL OR to_regclass(roka.warm_of(l."table")) IS NULL;
  UPDATE roka.warm_link SET live = false;
  INSERT INTO roka.warm_link (kind, nth, "table", under, via, among, moment)
    SELECT kind, nth, "table", under, via, among, moment FROM jsonb_populate_recordset(NULL::roka.warm_link, p_links);
  PERFORM roka.warm_fit();
END $$;

-- Makes the warm tables of a kind that are not there; whether it made any.
CREATE FUNCTION roka.warm_make(p_kind text) RETURNS boolean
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
    EXECUTE format('CREATE TABLE %s (roka_warm_since timestamptz NOT NULL) INHERITS (%s)', roka.warm_of(t), to_regclass(t));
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
CREATE FUNCTION roka.warm_unmake() RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp SET lock_timeout = '3s' AS $$
DECLARE
  t     record;
  still boolean;
BEGIN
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
  FOR t IN SELECT DISTINCT "table" AS name FROM roka.warm_link WHERE to_regclass("table") IS NOT NULL LOOP
    PERFORM roka.warm_watch(t.name, 'there once', '', NULL);
    PERFORM roka.warm_watch(t.name, 'pointed to', '', NULL);
  END LOOP;
  DELETE FROM roka.warm_link WHERE NOT live;
  DELETE FROM roka.warm_brought_back;
  RETURN true;
END $$;

CREATE FUNCTION roka.warm_columns(p_table text) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT string_agg(quote_ident(attname), ', ' ORDER BY attnum) FROM pg_attribute
  WHERE attrelid = to_regclass(p_table) AND attnum > 0 AND NOT attisdropped AND attgenerated = ''
$$;

-- Which rows of a table move, given the ids of those they belong to by the number of their link in $1.
CREATE FUNCTION roka.warm_which(l roka.warm_link, p_as text) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
  SELECT format('%s.%I = ANY (ARRAY(SELECT jsonb_array_elements_text($1->%L)::uuid))', p_as, coalesce(l.via, 'id'), coalesce(l.under, 0)::text)
    || CASE WHEN l.among IS NULL THEN '' ELSE format(' AND %s.%I = %L', p_as, l.among[1], l.among[2]) END
$$;

-- The one way from the hot side to the warm one and back: some records of a kind with all that is theirs. Copies, compares every row
-- whole, takes away what was copied, counts; whatever differs undoes all of it. `held` are those that something else still points to,
-- by its table: they stay, and it is no error.
CREATE FUNCTION roka.warm_move(p_kind text, p_ids uuid[], p_away boolean, p_at timestamptz, OUT moved bigint, OUT lines bigint, OUT held jsonb)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  links  roka.warm_link[];
  l      roka.warm_link;
  m      roka.warm_link;
  k      record;
  sets   jsonb;
  ids    uuid[];
  stay   uuid[];
  found  uuid[];
  origin text[];
  goal   text[];
  puts   text;
  takes  text;
  counts text;
  n      bigint[];
  gone   bigint[];
  unlike bigint;
BEGIN
  moved := 0; lines := 0; held := '{}';
  SELECT array_agg(c ORDER BY c.nth) INTO links FROM roka.warm_link c WHERE c.kind = p_kind AND (c.live OR NOT p_away);
  IF links IS NULL THEN
    RAISE EXCEPTION 'records of this kind are not put aside: %', p_kind;
  END IF;
  FOREACH l IN ARRAY links LOOP
    IF to_regclass(roka.warm_of(l."table")) IS NULL THEN
      IF p_away THEN
        RAISE EXCEPTION 'it has no warm table: %', l."table";
      END IF;
      links := ARRAY(SELECT c FROM unnest(links) c WHERE c.nth <> l.nth ORDER BY c.nth);
      CONTINUE;
    END IF;
    origin[l.nth] := CASE WHEN p_away THEN 'ONLY ' || to_regclass(l."table") ELSE roka.warm_of(l."table") END;
    goal[l.nth] := CASE WHEN p_away THEN roka.warm_of(l."table") ELSE to_regclass(l."table")::text END;
  END LOOP;
  IF cardinality(links) = 0 THEN
    RETURN;
  END IF;
  PERFORM set_config('roka.old', 'moves', true), set_config('roka.removing', 'yes', true);

  l := links[1];
  EXECUTE format('SELECT ARRAY(SELECT t.id FROM %s AS t WHERE t.id = ANY ($1)%s ORDER BY t.id FOR UPDATE)',
    origin[0], CASE WHEN l.among IS NULL THEN '' ELSE format(' AND t.%I = %L', l.among[1], l.among[2]) END) INTO ids USING p_ids;
  LOOP
    IF cardinality(ids) = 0 THEN
      PERFORM set_config('roka.old', '', true), set_config('roka.removing', '', true);
      RETURN;
    END IF;
    sets := jsonb_build_object('0', to_jsonb(ids));
    FOREACH l IN ARRAY links LOOP
      CONTINUE WHEN l.nth = 0 OR NOT EXISTS (SELECT FROM unnest(links) c WHERE c.under = l.nth);
      EXECUTE format('SELECT ARRAY(SELECT t.id FROM %s AS t WHERE %s ORDER BY t.id FOR UPDATE)', origin[l.nth], roka.warm_which(l, 't')) INTO found USING sets;
      sets := sets || jsonb_build_object(l.nth::text, to_jsonb(found));
    END LOOP;
    EXIT WHEN NOT p_away;
    stay := '{}';
    FOREACH l IN ARRAY links LOOP
      FOR k IN
        SELECT c.relkind, c.oid::regclass AS whose, n.nspname || '.' || c.relname AS named, h.own, h.theirs
        FROM pg_constraint f JOIN pg_class c ON c.oid = f.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace,
          LATERAL roka.warm_keys(c.oid::regclass::text) h
        WHERE f.contype = 'f' AND f.confrelid = to_regclass(l."table") AND f.conparentid = 0 AND n.nspname <> 'roka_warm' AND h.name = f.conname
          AND NOT EXISTS (SELECT FROM unnest(links) o WHERE to_regclass(o."table") = c.oid AND o.under = l.nth AND h.own = ARRAY[o.via] AND h.theirs = '{id}' AND o.among IS NULL)
      LOOP
        EXECUTE format('SELECT ARRAY(SELECT DISTINCT t.%I FROM %s AS t WHERE %s AND EXISTS (SELECT FROM %s%s AS c WHERE (%s) = (%s) AND (%s) IS NOT TRUE))',
          coalesce(l.via, 'id'), origin[l.nth], roka.warm_which(l, 't'),
          CASE k.relkind WHEN 'p' THEN '' ELSE 'ONLY ' END, k.whose,
          (SELECT string_agg(format('c.%I', o), ', ') FROM unnest(k.own) o), (SELECT string_agg(format('t.%I', o), ', ') FROM unnest(k.theirs) o),
          coalesce((SELECT string_agg('(' || roka.warm_which(o, 'c') || ')', ' OR ') FROM unnest(links) o WHERE to_regclass(o."table") = k.whose), 'false'))
          INTO found USING sets;
        CONTINUE WHEN cardinality(found) = 0;
        m := l;
        WHILE m.under > 0 LOOP
          SELECT * INTO m FROM unnest(links) c WHERE c.nth = m.under;
          EXECUTE format('SELECT ARRAY(SELECT DISTINCT t.%I FROM %s AS t WHERE t.id = ANY ($1))', m.via, origin[m.nth]) INTO found USING found;
        END LOOP;
        stay := stay || found;
        held := held || jsonb_build_object(k.named, coalesce(held->k.named, '[]') || to_jsonb(found));
      END LOOP;
    END LOOP;
    EXIT WHEN cardinality(stay) = 0;
    ids := ARRAY(SELECT u FROM unnest(ids) u WHERE u <> ALL (stay) ORDER BY u);
  END LOOP;

  -- In one statement each: what they point to among themselves is looked at once all of them are there, and gone.
  SELECT string_agg(format('w%1$s AS (INSERT INTO %2$s (%3$s%4$s) OVERRIDING SYSTEM VALUE SELECT %3$s%5$s FROM %6$s AS t WHERE %7$s RETURNING 1)',
      c.nth, goal[c.nth], roka.warm_columns(c."table"), CASE WHEN p_away THEN ', roka_warm_since' ELSE '' END, CASE WHEN p_away THEN ', $2' ELSE '' END,
      origin[c.nth], roka.warm_which(c, 't')), ', ' ORDER BY c.nth),
    string_agg(format('w%1$s AS (DELETE FROM %2$s AS t WHERE %3$s RETURNING 1)', c.nth, origin[c.nth], roka.warm_which(c, 't')), ', ' ORDER BY c.nth),
    string_agg(format('(SELECT count(*) FROM w%s)', c.nth), ', ' ORDER BY c.nth)
    INTO puts, takes, counts FROM unnest(links) c;
  EXECUTE format('WITH %s SELECT ARRAY[%s] WHERE $2 IS NOT NULL', puts, counts) INTO n USING sets, p_at;
  FOREACH l IN ARRAY links LOOP
    EXECUTE format('SELECT count(*) FROM (SELECT ROW(%1$s)::text FROM %2$s AS t WHERE %4$s EXCEPT ALL SELECT ROW(%1$s)::text FROM %3$s AS t WHERE %4$s) AS lacks',
      roka.warm_columns(l."table"), origin[l.nth], CASE WHEN p_away THEN goal[l.nth] ELSE 'ONLY ' || goal[l.nth] END, roka.warm_which(l, 't')) INTO unlike USING sets;
    IF unlike <> 0 THEN
      RAISE EXCEPTION '% rows of % are not there as they were', unlike, l."table";
    END IF;
  END LOOP;
  EXECUTE format('WITH %s SELECT ARRAY[%s] WHERE $1 IS NOT NULL', takes, counts) INTO gone USING sets;
  IF n <> gone OR n[1] <> cardinality(ids) THEN
    RAISE EXCEPTION 'not as many were taken away as were put there: % and %', gone, n;
  END IF;
  PERFORM set_config('roka.old', '', true), set_config('roka.removing', '', true);
  IF p_away THEN
    DELETE FROM roka.warm_brought_back WHERE kind = p_kind AND record_id = ANY (ids);
  END IF;
  moved := cardinality(ids);
  lines := (SELECT sum(u) FROM unnest(n) u);
END $$;

-- What is old and has to come back before these do, for they point to it.
CREATE FUNCTION roka.warm_needed(p_kind text, p_ids uuid[]) RETURNS TABLE (needed_kind text, id uuid)
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l     roka.warm_link;
  m     roka.warm_link;
  t     roka.warm_link;
  k     record;
  sets  jsonb := jsonb_build_object('0', to_jsonb(p_ids));
  found uuid[];
BEGIN
  FOR l IN SELECT * FROM roka.warm_link c WHERE c.kind = p_kind ORDER BY c.nth LOOP
    CONTINUE WHEN to_regclass(roka.warm_of(l."table")) IS NULL;
    IF l.nth > 0 AND EXISTS (SELECT FROM roka.warm_link c WHERE c.kind = p_kind AND c.under = l.nth) THEN
      EXECUTE format('SELECT ARRAY(SELECT t.id FROM %s AS t WHERE %s)', roka.warm_of(l."table"), roka.warm_which(l, 't')) INTO found USING sets;
      sets := sets || jsonb_build_object(l.nth::text, to_jsonb(found));
    END IF;
    FOR k IN SELECT * FROM roka.warm_keys(l."table") h WHERE h.target IS NOT NULL LOOP
      FOR t IN SELECT * FROM roka.warm_link c WHERE c."table" = k.target LOOP
        CONTINUE WHEN to_regclass(roka.warm_of(t."table")) IS NULL OR (t.kind = p_kind AND t.nth = l.under AND k.own = ARRAY[l.via]);
        EXECUTE format('SELECT ARRAY(SELECT DISTINCT o.%I FROM %s AS o JOIN %s AS t ON (%s) = (%s) WHERE %s%s)',
          coalesce(t.via, 'id'), roka.warm_of(t."table"), roka.warm_of(l."table"),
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
END $$;

-- The latest moment there is among the old of a kind; none where nothing is.
CREATE FUNCTION roka.warm_last(p_kind text) RETURNS timestamptz
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  l    roka.warm_link;
  last timestamptz;
BEGIN
  SELECT * INTO l FROM roka.warm_link c WHERE c.kind = p_kind AND c.nth = 0;
  IF to_regclass(roka.warm_of(l."table")) IS NOT NULL THEN
    EXECUTE format('SELECT max(%I) FROM %s%s', l.moment, roka.warm_of(l."table"), CASE WHEN l.among IS NULL THEN '' ELSE format(' WHERE %I = %L', l.among[1], l.among[2]) END) INTO last;
  END IF;
  RETURN last;
END $$;

CREATE FUNCTION roka.warm_since(p_table text, p_id uuid) RETURNS timestamptz
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  since timestamptz;
BEGIN
  IF to_regclass(roka.warm_of(p_table)) IS NOT NULL THEN
    EXECUTE format('SELECT roka_warm_since FROM %s WHERE id = $1', roka.warm_of(p_table)) INTO since USING p_id;
  END IF;
  RETURN since;
END $$;

CREATE OR REPLACE FUNCTION roka.forget_account(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  own   uuid[];
  other bigint;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM roka_accounts.account WHERE id = p_account AND state = 'closed') THEN
    RAISE EXCEPTION 'only of an account that is closed';
  END IF;
  PERFORM set_config('roka.removing', 'yes', true), set_config('roka.old', 'forgets', true);
  own := ARRAY(SELECT id FROM roka.audit WHERE account_id = p_account AND id > p_after ORDER BY id LIMIT p_most);
  UPDATE roka.audit SET address = NULL, agent = '', detail = NULL WHERE id = ANY (own);
  WITH these AS (SELECT id FROM roka.audit WHERE personal_of = p_account LIMIT p_most)
  UPDATE roka.audit a SET changes = changes - personal, personal = NULL, personal_of = NULL FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS other = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  cleared := cardinality(own) + other;
  IF cardinality(own) >= p_most OR other >= p_most THEN
    last := coalesce(own[cardinality(own)], p_after);
  END IF;
  IF cleared > 0 OR p_after = '00000000-0000-0000-0000-000000000000' THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', p_account, cleared);
  END IF;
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
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  RETURN n;
END $$;
