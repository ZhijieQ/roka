-- Whatever alters who holds what has the mark of it become another, whoever writes it and whether he says so or not: once in a
-- transaction, and only as it is committed, so that nobody waits for one who is still at work.
CREATE FUNCTION roka_permissions.rights_are_others() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('roka.rights_in', true) IS DISTINCT FROM pg_current_xact_id()::text THEN
    UPDATE roka.in_memory SET rights = gen_random_uuid();
    PERFORM set_config('roka.rights_in', pg_current_xact_id()::text, true);
  END IF;
  RETURN NULL;
END
$$;
CREATE CONSTRAINT TRIGGER rights_are_others AFTER INSERT OR UPDATE OR DELETE ON roka_permissions.role
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE CONSTRAINT TRIGGER rights_are_others AFTER INSERT OR UPDATE OR DELETE ON roka_permissions.grant
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE CONSTRAINT TRIGGER rights_are_others AFTER INSERT OR UPDATE OR DELETE ON roka_permissions.pause
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE CONSTRAINT TRIGGER rights_are_others AFTER INSERT OR UPDATE OR DELETE ON roka_permissions.stand_in
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION roka_permissions.rights_are_others();
CREATE CONSTRAINT TRIGGER rights_are_others AFTER UPDATE OF state, kind ON roka_accounts.account
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN ((OLD.state, OLD.kind) IS DISTINCT FROM (NEW.state, NEW.kind))
  EXECUTE FUNCTION roka_permissions.rights_are_others();
