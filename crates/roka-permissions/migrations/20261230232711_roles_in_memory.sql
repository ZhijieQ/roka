-- not beside the program before: at every request of somebody signed in it reads roka_permissions.version, which is gone; it stops before this runs, and does not come back
-- Whatever alters a role has the marks of the roles and of who holds what become others.
CREATE FUNCTION roka_permissions.roles_are_others() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('roka.roles_in', true) IS DISTINCT FROM pg_current_xact_id()::text THEN
    UPDATE roka.in_memory SET roles = gen_random_uuid(), rights = gen_random_uuid();
    PERFORM set_config('roka.roles_in', pg_current_xact_id()::text, true), set_config('roka.rights_in', pg_current_xact_id()::text, true);
  END IF;
  RETURN NULL;
END
$$;
DROP TRIGGER rights_are_others ON roka_permissions.role;
CREATE CONSTRAINT TRIGGER roles_are_others AFTER INSERT OR UPDATE OR DELETE ON roka_permissions.role
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION roka_permissions.roles_are_others();

-- A table that is emptied at once has no rows to tell of.
CREATE TRIGGER roles_are_gone AFTER TRUNCATE ON roka_permissions.role FOR EACH STATEMENT EXECUTE FUNCTION roka_permissions.roles_are_others();
CREATE TRIGGER rights_are_gone AFTER TRUNCATE ON roka_permissions.grant FOR EACH STATEMENT EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE TRIGGER rights_are_gone AFTER TRUNCATE ON roka_permissions.pause FOR EACH STATEMENT EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE TRIGGER rights_are_gone AFTER TRUNCATE ON roka_permissions.stand_in FOR EACH STATEMENT EXECUTE FUNCTION roka_permissions.rights_are_others();

CREATE OR REPLACE FUNCTION roka_permissions.also(p_has text, p_gets text) RETURNS bigint
LANGUAGE sql AS $$
  WITH changed AS (
    UPDATE roka_permissions.role SET permissions = permissions || p_gets
    WHERE p_has = ANY (permissions) AND p_gets <> ALL (permissions) RETURNING 1)
  SELECT count(*) FROM changed
$$;

DROP TABLE roka_permissions.version;
