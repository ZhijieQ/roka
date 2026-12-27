-- Of an account that is closed, and of no other, whatever the running program asks for: what the audit has of where he came from and
-- of his personal data goes (`roka.forget_in_audit`).
CREATE FUNCTION roka_accounts.forget(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  IF NOT EXISTS (SELECT FROM roka_accounts.account WHERE id = p_account AND state = 'closed') THEN
    RAISE EXCEPTION 'only of an account that is closed';
  END IF;
  SELECT f.cleared, f.last INTO cleared, last FROM roka.forget_in_audit(p_account, p_at, p_after, p_most) f;
END $$;
