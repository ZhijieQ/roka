-- Takes out of the audit where somebody came from and with what, and his personal data in what others changed of his. What he did
-- stays, by his number. So many lines at once, from `p_after` on; `last` is where to go on from, and nothing once all of it is done.
-- With the rights of whoever calls it: the running program has none to change the audit. The module that knows when somebody is
-- gone has a function of its own that looks, and calls this one.
CREATE FUNCTION roka.forget_in_audit(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  own   uuid[];
  other bigint;
BEGIN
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

DROP FUNCTION roka.forget_account(uuid, timestamptz, uuid, integer);
