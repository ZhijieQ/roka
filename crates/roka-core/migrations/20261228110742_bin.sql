-- What was deleted, whole: each record in a block of its own, pressed as what is old is, with all that went with it. Its files stay where
-- they are. Nothing here goes by itself.
CREATE TABLE roka.bin (
  id         uuid PRIMARY KEY DEFAULT uuidv7(), -- in the order in which they were deleted
  kind       text NOT NULL,
  record_id  uuid NOT NULL,
  at         timestamptz NOT NULL,
  account_id uuid,
  operation  text NOT NULL,         -- for which it was locked when it was deleted; empty: for one without a name
  asked      text[] NOT NULL,       -- the permissions that one asked for
  own        boolean NOT NULL,      -- it let one's own
  records    jsonb NOT NULL,        -- by kind: the ids of all records in it
  shapes     jsonb NOT NULL,        -- by table: which edition of its columns (roka_cold.shape)
  names      bytea NOT NULL,        -- a filter of the ids that are named in it
  keys       text[] NOT NULL,       -- by which keys something in it is sealed
  size       integer NOT NULL,
  sum        bytea NOT NULL,
  body       bytea NOT NULL,
  UNIQUE (kind, record_id)
);
ALTER TABLE roka.bin ALTER COLUMN body SET STORAGE EXTERNAL;
CREATE INDEX bin_by_kind ON roka.bin (kind, id);
CREATE INDEX bin_by_table ON roka.bin USING gin (shapes);

-- Why it is not known what rows of the edition before became in this one: what was deleted before it does not come back.
ALTER TABLE roka_cold.shape ADD COLUMN lost text;

-- Which edition each of these tables is of now.
CREATE FUNCTION roka.bin_shapes(p_tables text[]) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  INSERT INTO roka_cold.shape ("table", edition, columns, made) SELECT t, 1, s.columns, s.made
    FROM unnest(p_tables) AS t, LATERAL roka.cold_shape(t) s
    WHERE NOT EXISTS (SELECT FROM roka_cold.shape o WHERE o."table" = t) ON CONFLICT DO NOTHING;
  RETURN (SELECT jsonb_object_agg(e."table", e.edition) FROM
    (SELECT s."table", max(s.edition) AS edition FROM roka_cold.shape s WHERE s."table" = ANY (p_tables) GROUP BY 1) e);
END $$;

CREATE OR REPLACE FUNCTION roka.cold_shapes_unused() RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  n bigint;
BEGIN
  DELETE FROM roka_cold.shape s WHERE s.edition < (SELECT max(o.edition) FROM roka_cold.shape o WHERE o."table" = s."table")
    AND NOT EXISTS (SELECT FROM roka_cold.block b WHERE (b.shapes->>s."table")::integer <= s.edition)
    AND NOT EXISTS (SELECT FROM roka.bin b WHERE (b.shapes->>s."table")::integer <= s.edition);
  GET DIAGNOSTICS n = ROW_COUNT;
  RETURN n;
END $$;

-- The tables whose rows go when a row of another does, by a foreign key to its id: what the database takes away by itself.
CREATE FUNCTION roka.goes_by_key() RETURNS TABLE (holder text, via text, of text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT format('%I.%I', n.nspname, c.relname), a.attname::text, format('%I.%I', tn.nspname, t.relname)
  FROM pg_constraint f JOIN pg_class c ON c.oid = f.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_class t ON t.oid = f.confrelid JOIN pg_namespace tn ON tn.oid = t.relnamespace
    JOIN pg_attribute a ON a.attrelid = f.conrelid AND a.attnum = f.conkey[1]
    JOIN pg_attribute k ON k.attrelid = f.confrelid AND k.attnum = f.confkey[1]
  WHERE f.contype = 'f' AND f.confdeltype = 'c' AND f.conparentid = 0 AND cardinality(f.conkey) = 1
    AND k.attname = 'id' AND k.atttypid = 'uuid'::regtype AND n.nspname <> 'roka_warm' ORDER BY 1, 2
$$;

-- The columns of a table that are written when a row is put back, and what each is taken from (`r`): what is no value in JSON is none.
CREATE FUNCTION roka.bin_columns(p_table text, OUT columns text, OUT come_from text)
LANGUAGE sql STABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT string_agg(quote_ident(attname), ', ' ORDER BY attnum),
    string_agg(CASE WHEN attnotnull AND atttypid IN ('json'::regtype, 'jsonb'::regtype) THEN format('coalesce(r.%I, ''null'')', attname) ELSE format('r.%I', attname) END, ', ' ORDER BY attnum)
  FROM pg_attribute WHERE attrelid = to_regclass(p_table) AND attnum > 0 AND NOT attisdropped AND attgenerated = ''
$$;
