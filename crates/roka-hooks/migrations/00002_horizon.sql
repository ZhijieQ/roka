-- How far what changed can be told: up to the oldest transaction still under way that writes in this database. The oldest of the
-- whole server (pg_snapshot_xmin) would wait for another database's transactions too, which can never write here: another
-- system's on a shared server, another test's. An in-progress transaction is of this database where a session here holds its
-- xid (pg_stat_activity, by the low 32 bits of the xid8), or it is prepared here. Sessions of other logins show no xid: everything
-- that writes the audit runs as the program's login.
CREATE FUNCTION roka_hooks.horizon() RETURNS xid8 LANGUAGE sql STABLE AS $$
  SELECT coalesce(min(x), pg_snapshot_xmax(pg_current_snapshot()))
  FROM pg_snapshot_xip(pg_current_snapshot()) AS x
  WHERE (x::text::numeric % 4294967296)::text IN (
    SELECT backend_xid::text FROM pg_stat_activity
    WHERE datname = current_database() AND backend_xid IS NOT NULL AND pid <> pg_backend_pid()
    UNION ALL
    SELECT transaction::text FROM pg_prepared_xacts WHERE database = current_database()
  )
$$;
