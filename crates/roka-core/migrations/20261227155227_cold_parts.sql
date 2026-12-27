-- What is left in a table of a record that was pressed is read by the blocks it is in too, a run of them at a time: by a backup. It is
-- written in their order, so an index that only says which blocks lie in which part of the table is enough, and next to nothing.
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
        UNION ALL SELECT false, CASE WHEN t.whole THEN 'USING brin (roka_warm_since)' ELSE 'USING brin (roka_block)' END, NULL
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
CREATE INDEX ON roka_cold.block USING brin (batch);
SELECT roka.warm_fit();
