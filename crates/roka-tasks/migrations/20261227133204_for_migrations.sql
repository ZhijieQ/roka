-- For a migration of a system that changes what a task is given: `p_to` is an expression over `input`, what one that waits was given. All of
-- the kind that are not done yet, those that stopped and those that come after a batch too. How many it changed.
--   SELECT roka_tasks.alter_input('shop.print', $$ input || '{"copies": 1}' $$);
CREATE FUNCTION roka_tasks.alter_input(p_name text, p_to text) RETURNS bigint
LANGUAGE plpgsql AS $$
DECLARE
  tasks bigint;
  after bigint;
BEGIN
  EXECUTE format('UPDATE roka_tasks.task SET input = (%s) WHERE name = $1', p_to) USING p_name;
  GET DIAGNOSTICS tasks = ROW_COUNT;
  EXECUTE format('UPDATE roka_tasks.batch SET then_input = (SELECT %s FROM (SELECT then_input AS input) was) WHERE then_name = $1 AND ended IS NULL', p_to) USING p_name;
  GET DIAGNOSTICS after = ROW_COUNT;
  RETURN tasks + after;
END
$$;

-- For one that calls a task another name.
CREATE FUNCTION roka_tasks.rename_task(p_from text, p_to text) RETURNS bigint
LANGUAGE sql AS $$
  WITH tasks AS (UPDATE roka_tasks.task SET name = p_to WHERE name = p_from RETURNING 1),
  after AS (UPDATE roka_tasks.batch SET then_name = p_to WHERE then_name = p_from RETURNING 1),
  paused AS (UPDATE roka_tasks.kind k SET name = p_to WHERE k.name = p_from AND NOT EXISTS (SELECT FROM roka_tasks.kind WHERE name = p_to))
  SELECT (SELECT count(*) FROM tasks) + (SELECT count(*) FROM after)
$$;

-- For one that calls a deadline another name, and for one that has it no more: with the task of that name that sees to each.
CREATE FUNCTION roka_tasks.rename_deadline(p_from text, p_to text) RETURNS bigint
LANGUAGE sql AS $$
  WITH renamed AS (UPDATE roka_tasks.deadline SET name = p_to WHERE name = p_from RETURNING 1),
  tasks AS (UPDATE roka_tasks.task SET name = p_to WHERE name = p_from)
  SELECT count(*) FROM renamed
$$;
CREATE FUNCTION roka_tasks.drop_deadline(p_name text) RETURNS bigint
LANGUAGE sql AS $$
  WITH gone AS (DELETE FROM roka_tasks.deadline WHERE name = p_name RETURNING 1),
  tasks AS (DELETE FROM roka_tasks.task WHERE name = p_name)
  SELECT count(*) FROM gone
$$;
