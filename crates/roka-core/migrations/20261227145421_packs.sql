-- Where there is a cheaper place, blocks of a kind lie there, many in one pack, and what is written beside them stays here. A pack is written
-- down here before anything is there, and is taken away there only where it is said here that it is not needed.
CREATE TABLE roka_cold.pack (
  name        text PRIMARY KEY,
  kind        text NOT NULL,
  begun_at    timestamptz NOT NULL,
  edition     integer NOT NULL DEFAULT 0, -- how many times it was written whole
  size        bigint NOT NULL DEFAULT 0,
  sum         bytea,                    -- SHA-256 of all of it
  written_at  timestamptz,
  renews      boolean NOT NULL DEFAULT false, -- something in it is another now: it is to be written again, under the same name
  clears      boolean NOT NULL DEFAULT false, -- and what is there has something in it of somebody who left
  carried     bytea,                    -- the sum of the one that a whole backup has
  in_copies   boolean NOT NULL DEFAULT false, -- a backup that is kept has it, in one edition or another
  proven_at   timestamptz,              -- when all of it was last read there
  wrong       text CHECK (wrong IN ('missing', 'damaged')),
  unwanted_at timestamptz               -- none of its blocks is needed any more
);
ALTER TABLE roka_cold.block ALTER body DROP NOT NULL,
  ADD COLUMN pack   text REFERENCES roka_cold.pack,
  ADD COLUMN start  bigint,             -- where in the pack it begins, and how long it is there
  ADD COLUMN length integer,
  ADD COLUMN packed integer,            -- the edition of it that is there
  ADD CHECK (body IS NOT NULL OR packed IS NOT DISTINCT FROM edition);
CREATE INDEX ON roka_cold.block (pack);
CREATE TRIGGER roka_cold_is_kept BEFORE INSERT OR UPDATE OR DELETE ON roka_cold.pack FOR EACH ROW EXECUTE FUNCTION roka.warm_is_kept();

ALTER TABLE roka.old_state
  ADD COLUMN packs_away      boolean NOT NULL DEFAULT false, -- the second place did not answer the last time
  ADD COLUMN packs_looked_at timestamptz,
  ADD COLUMN packs_unknown   bigint NOT NULL DEFAULT 0, -- so many are there that are not written down here
  ADD COLUMN copied_at       timestamptz;               -- when a backup last had all the packs there were

-- A block that is written anew has its pack written again; one that goes, where there is something in it of somebody who left.
CREATE FUNCTION roka.cold_pack_is_behind() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  his boolean := EXISTS (SELECT FROM roka_cold.forget f WHERE f.kind = old.kind AND f.done < old.id);
BEGIN
  UPDATE roka_cold.pack SET renews = true, clears = clears OR his WHERE name = old.pack AND (his OR TG_OP = 'UPDATE');
  RETURN NULL;
END $$;
CREATE TRIGGER roka_cold_pack_is_behind AFTER UPDATE OF edition ON roka_cold.block FOR EACH ROW WHEN (old.pack IS NOT NULL AND new.edition <> old.edition)
  EXECUTE FUNCTION roka.cold_pack_is_behind();
CREATE TRIGGER roka_cold_pack_is_less AFTER DELETE ON roka_cold.block FOR EACH ROW WHEN (old.pack IS NOT NULL) EXECUTE FUNCTION roka.cold_pack_is_behind();

-- Has the next blocks of one kind lie in a pack from here on, where there are enough of them: what it is called.
CREATE FUNCTION roka.cold_pack_begin(p_least bigint, p_at timestamptz) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  its    text;
  called text := 'pack-' || gen_random_uuid();
BEGIN
  SELECT b.kind INTO its FROM roka_cold.block b WHERE b.pack IS NULL GROUP BY b.kind HAVING sum(octet_length(b.body)) >= p_least ORDER BY b.kind LIMIT 1;
  IF NOT FOUND THEN
    RETURN NULL;
  END IF;
  PERFORM set_config('roka.old', 'moves', true);
  INSERT INTO roka_cold.pack (name, kind, begun_at) VALUES (called, its, p_at);
  UPDATE roka_cold.block b SET pack = called FROM (
      SELECT o.id, sum(octet_length(o.body)) OVER (ORDER BY o.id) - octet_length(o.body) AS before FROM roka_cold.block o WHERE o.kind = its AND o.pack IS NULL) n
    WHERE n.id = b.id AND n.before < p_least;
  PERFORM set_config('roka.old', '', true);
  RETURN called;
END $$;

-- Has these blocks of a pack lie here again, as they are there: before it is written anew. Where the database was put back to an earlier day
-- they may be later ones there.
CREATE FUNCTION roka.cold_pack_back(p_name text, p_ids bigint[], p_editions integer[], p_sizes integer[], p_shapes jsonb[], p_bodies bytea[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.block b SET body = i.body, sum = sha256(i.body), size = i.size, shapes = i.shapes, edition = i.edition
    FROM unnest(p_ids, p_editions, p_sizes, p_shapes, p_bodies) AS i (id, edition, size, shapes, body) WHERE b.id = i.id AND b.pack = p_name AND b.body IS NULL AND i.edition >= b.edition;
  PERFORM set_config('roka.old', '', true);
END $$;

-- It is there, read back whole: what in it is another here meanwhile has it written once more.
CREATE FUNCTION roka.cold_pack_written(p_name text, p_size bigint, p_sum bytea, p_ids bigint[], p_editions integer[], p_starts bigint[], p_lengths integer[], p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  behind boolean;
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.block b SET start = i.start, length = i.length, packed = i.edition
    FROM unnest(p_ids, p_editions, p_starts, p_lengths) AS i (id, edition, start, length) WHERE b.id = i.id AND b.pack = p_name AND b.body IS NOT NULL;
  behind := EXISTS (SELECT FROM roka_cold.block b WHERE b.pack = p_name AND b.packed IS DISTINCT FROM b.edition)
    OR EXISTS (SELECT FROM unnest(p_ids) u WHERE NOT EXISTS (SELECT FROM roka_cold.block b WHERE b.id = u));
  UPDATE roka_cold.pack SET edition = edition + 1, size = p_size, sum = p_sum, written_at = p_at, proven_at = p_at, wrong = NULL, renews = behind, clears = clears AND behind WHERE name = p_name;
  PERFORM set_config('roka.old', '', true);
END $$;

-- What was read there: what it is, or what is wrong with it. One of which all is here too is only written again. Whether it was right before.
CREATE FUNCTION roka.cold_pack_seen(p_name text, p_size bigint, p_sum bytea, p_wrong text, p_at timestamptz) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  was   text;
  whole boolean := NOT EXISTS (SELECT FROM roka_cold.block b WHERE b.pack = p_name AND b.body IS NULL);
BEGIN
  SELECT p.wrong INTO was FROM roka_cold.pack p WHERE p.name = p_name FOR UPDATE;
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.pack SET size = coalesce(p_size, size), sum = coalesce(p_sum, sum), proven_at = CASE WHEN p_wrong IS NULL THEN p_at ELSE proven_at END,
    wrong = CASE WHEN whole THEN NULL ELSE p_wrong END, renews = renews OR (whole AND p_wrong IS NOT NULL) WHERE name = p_name;
  PERFORM set_config('roka.old', '', true);
  RETURN was IS NULL AND NOT whole AND p_wrong IS NOT NULL;
END $$;

-- A whole backup has these, as they are by their sums.
CREATE FUNCTION roka.cold_packs_carried(p_names text[], p_sums bytea[], p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.pack p SET carried = i.sum, in_copies = true FROM unnest(p_names, p_sums) AS i (name, sum) WHERE p.name = i.name;
  PERFORM set_config('roka.old', '', true);
  UPDATE roka.old_state SET copied_at = p_at;
END $$;
-- The backups that are kept have these, and no others.
CREATE FUNCTION roka.cold_packs_in_copies(p_names text[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.pack p SET in_copies = p.name = ANY (p_names) WHERE p.in_copies IS DISTINCT FROM (p.name = ANY (p_names));
  PERFORM set_config('roka.old', '', true);
END $$;

-- What is in a pack that is there and in a backup lies here no more; how many blocks.
CREATE FUNCTION roka.cold_pack_goes(p_name text) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  n bigint;
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.block b SET body = NULL FROM roka_cold.pack p
    WHERE p.name = p_name AND b.pack = p.name AND p.carried = p.sum AND p.wrong IS NULL AND NOT p.renews AND b.packed = b.edition AND b.body IS NOT NULL;
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.old', '', true);
  RETURN n;
END $$;

-- Says of the packs in which no block is any more that they are not needed.
CREATE FUNCTION roka.cold_packs_unwanted(p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  UPDATE roka_cold.pack p SET unwanted_at = p_at WHERE p.unwanted_at IS NULL AND NOT EXISTS (SELECT FROM roka_cold.block b WHERE b.pack = p.name);
  PERFORM set_config('roka.old', '', true);
END $$;
-- It was taken away there.
CREATE FUNCTION roka.cold_pack_gone(p_name text) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  PERFORM set_config('roka.old', 'moves', true);
  DELETE FROM roka_cold.pack WHERE name = p_name AND unwanted_at IS NOT NULL;
  PERFORM set_config('roka.old', '', true);
END $$;
