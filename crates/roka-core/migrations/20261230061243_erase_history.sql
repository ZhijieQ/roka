ALTER TABLE roka.audit ADD COLUMN salt_rest bytea;

CREATE TABLE roka.audit_erased (
  id         uuid PRIMARY KEY,
  at         timestamptz NOT NULL,
  action     text NOT NULL,
  account_id uuid,
  fields     text[] NOT NULL,
  prints     bytea NOT NULL,
  salt_rest  bytea NOT NULL,
  salt_own   bytea,
  own_of     uuid,
  signed     bytea NOT NULL
);
CREATE INDEX audit_erased_own ON roka.audit_erased (own_of) WHERE own_of IS NOT NULL;

ALTER TABLE roka.removal DROP CONSTRAINT removal_what_check,
  ADD CHECK (what IN ('account', 'audit', 'record')),
  ADD COLUMN kind text, ADD COLUMN record_id uuid, ADD COLUMN fields text[], ADD COLUMN action text,
  ADD CHECK ((what = 'record') = (record_id IS NOT NULL));

CREATE FUNCTION roka.erase_in_audit(p_kind text, p_record uuid, p_fields text[], p_at timestamptz, p_action text, p_notes jsonb) RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  n bigint;
BEGIN
  PERFORM set_config('roka.removing', 'yes', true), set_config('roka.old', 'forgets', true);
  UPDATE roka.audit SET changes = changes - p_fields, salt_rest = NULL, salt_changes = NULL,
    personal = CASE WHEN personal IS NOT NULL THEN ARRAY(SELECT u FROM unnest(personal) u WHERE u <> ALL (p_fields)) END
    WHERE kind = p_kind AND record_id = p_record AND changes ?| p_fields;
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  INSERT INTO roka.audit_erased AS was SELECT * FROM jsonb_populate_recordset(NULL::roka.audit_erased, p_notes)
    ON CONFLICT (id) DO UPDATE SET at = excluded.at, action = excluded.action, account_id = excluded.account_id, fields = excluded.fields,
      prints = excluded.prints, salt_rest = excluded.salt_rest, salt_own = excluded.salt_own, own_of = excluded.own_of, signed = excluded.signed;
  INSERT INTO roka.removal (at, what, kind, record_id, fields, action, rows) VALUES (p_at, 'record', p_kind, p_record, p_fields, p_action, n);
  RETURN n;
END $$;

CREATE OR REPLACE FUNCTION roka.forget_in_audit(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  own   uuid[];
  other bigint;
BEGIN
  PERFORM set_config('roka.removing', 'yes', true), set_config('roka.old', 'forgets', true);
  own := ARRAY(SELECT id FROM roka.audit WHERE account_id = p_account AND id > p_after ORDER BY id LIMIT p_most);
  UPDATE roka.audit SET address = NULL, agent = '', detail = NULL, salt_whence = NULL WHERE id = ANY (own);
  WITH these AS (SELECT id FROM roka.audit WHERE personal_of = p_account LIMIT p_most)
  UPDATE roka.audit a SET changes = changes - personal, personal = NULL, personal_of = NULL, salt_changes = NULL FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS other = ROW_COUNT;
  UPDATE roka.audit_erased e SET salt_own = NULL, own_of = NULL
    WHERE e.own_of = p_account AND NOT EXISTS (SELECT FROM roka.audit a WHERE a.id = e.id AND a.personal_of = p_account);
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  cleared := cardinality(own) + other;
  IF cardinality(own) >= p_most OR other >= p_most THEN
    last := coalesce(own[cardinality(own)], p_after);
  END IF;
  IF cleared > 0 OR p_after = '00000000-0000-0000-0000-000000000000' THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', p_account, cleared);
  END IF;
END $$;

ALTER TABLE roka_cold.forget ADD COLUMN what text NOT NULL DEFAULT 'account' CHECK (what IN ('account', 'record'));

CREATE OR REPLACE FUNCTION roka.cold_forget(p_what jsonb) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
  INSERT INTO roka_cold.forget (what, account, kind, "table", his, sets, heads, still, names, at)
    SELECT DISTINCT ON (l.kind) f.what, f.account, l.kind, f."table", f.his, nullif(f.sets, 'null'), nullif(f.heads, 'null'), f.still, nullif(f.names, 'null'), f.at
    FROM jsonb_populate_record(NULL::roka_cold.forget, p_what) f JOIN roka.warm_link l ON l."table" = f."table" AND l.cold
    WHERE f.still IS NOT NULL OR EXISTS (SELECT FROM roka_cold.block b WHERE b.kind = l.kind)
$$;

CREATE OR REPLACE FUNCTION roka.cold_forgot(p_id bigint, p_done bigint, p_rows bigint, p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  f roka_cold.forget;
BEGIN
  UPDATE roka_cold.forget SET done = greatest(done, coalesce(p_done, done)), rows = rows + p_rows WHERE id = p_id RETURNING * INTO f;
  IF p_done IS NOT NULL OR NOT FOUND THEN
    RETURN;
  END IF;
  DELETE FROM roka_cold.forget WHERE id = p_id;
  IF f.rows > 0 AND f.what = 'account' THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', f.account, f.rows);
  END IF;
END $$;
