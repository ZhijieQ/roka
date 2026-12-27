-- For a migration of a system that makes two permissions of one: whatever role the firm has with `p_has` in it has `p_gets` too. How many had not.
CREATE FUNCTION roka_permissions.also(p_has text, p_gets text) RETURNS bigint
LANGUAGE sql AS $$
  WITH changed AS (
    UPDATE roka_permissions.role SET permissions = permissions || p_gets
    WHERE p_has = ANY (permissions) AND p_gets <> ALL (permissions) RETURNING 1)
  , told AS (UPDATE roka_permissions.version SET n = n + 1 WHERE EXISTS (SELECT FROM changed))
  SELECT count(*) FROM changed
$$;
