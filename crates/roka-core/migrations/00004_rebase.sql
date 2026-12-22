-- The transaction numbers of another cluster: a database put back from a copy counts its transactions anew, from below the
-- numbers it brought along. What was done before it is then all of one moment (0), in the order of its ids, and comes before
-- whatever is done from now on. Says how many lines it moved.
CREATE FUNCTION roka.rebase_xids() RETURNS bigint
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE n bigint;
BEGIN
  PERFORM set_config('roka.removing', 'yes', true);
  UPDATE roka.audit SET xid = '0'::xid8 WHERE xid > pg_current_xact_id();
  GET DIAGNOSTICS n = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true);
  RETURN n;
END $$;
