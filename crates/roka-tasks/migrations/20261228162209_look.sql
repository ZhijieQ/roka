-- What is there to be done has numbers in the order it came: its id, or `came` where it came back. One look goes on from the number the last one
-- got to, and never from the beginning.
--
-- A transaction has its own number before any of its tasks has one: once those that were under way at a look are over, nothing can come any
-- more with a number from before it.
CREATE SEQUENCE roka_tasks.task_number;
SELECT setval('roka_tasks.task_number', last_value, is_called) FROM roka_tasks.task_id_seq;
ALTER TABLE roka_tasks.task ALTER COLUMN id DROP IDENTITY;
CREATE FUNCTION roka_tasks.next_number() RETURNS bigint LANGUAGE sql VOLATILE AS $$
  SELECT CASE WHEN pg_current_xact_id() IS NOT NULL THEN nextval('roka_tasks.task_number') END
$$;
ALTER TABLE roka_tasks.task ALTER COLUMN id SET DEFAULT roka_tasks.next_number(), ADD COLUMN came bigint;
CREATE INDEX task_came ON roka_tasks.task (came) WHERE came IS NOT NULL AND NOT stopped;

CREATE FUNCTION roka_tasks.comes_back() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.came := roka_tasks.next_number();
  RETURN NEW;
END $$;
CREATE TRIGGER comes_back BEFORE UPDATE ON roka_tasks.task FOR EACH ROW
  WHEN (NOT NEW.stopped AND (NEW.name <> OLD.name OR NEW.until IS NULL AND (OLD.until IS NOT NULL OR OLD.stopped OR NEW.at < OLD.at)))
  EXECUTE FUNCTION roka_tasks.comes_back();

-- How far the last look got; one row, made by the first look.
CREATE TABLE roka_tasks.look (
  one      boolean PRIMARY KEY DEFAULT true CHECK (one),
  names    text[] NOT NULL DEFAULT '{}',        -- every kind there ever was
  firsts   timestamptz[] NOT NULL DEFAULT '{}', -- of each, since when the first there is has been due; none: there is none
  seen     bigint NOT NULL DEFAULT 0,           -- of what has a number up to this, that holds
  ended    timestamptz NOT NULL DEFAULT '-infinity', -- nothing that is still somebody's was his only until before this
  now      bigint NOT NULL,                     -- the last number when this look began
  next     bigint NOT NULL DEFAULT 0,           -- `seen`, once every transaction before `next_xid` is over
  next_xid xid8 NOT NULL DEFAULT '0',
  next_at  timestamptz NOT NULL DEFAULT '-infinity'
) WITH (fillfactor = 10);
