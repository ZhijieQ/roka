-- What is tried again and does not go well is seen before it is given up: since when, and what refused it.
ALTER TABLE roka_tasks.task
  ADD COLUMN since   timestamptz, -- since when it has not gone well
  ADD COLUMN refusal jsonb;       -- where it was refused: the code, and what is missing
UPDATE roka_tasks.task SET since = at WHERE failed IS NOT NULL;
CREATE INDEX task_failing ON roka_tasks.task (since, id) WHERE failed IS NOT NULL AND NOT stopped;
