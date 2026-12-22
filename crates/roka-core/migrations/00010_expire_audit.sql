-- Looked for among the ids of those that are old enough: they are in the order of their moments. By the time alone, the last
-- that go were looked for through all that stays.
CREATE OR REPLACE FUNCTION roka.expire_audit(p_before timestamptz, p_most integer) RETURNS bigint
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
