-- What each kind has due is found by itself: one with a hundred thousand waiting does not stand before the others.
DROP INDEX roka_tasks.task_waiting;
CREATE INDEX task_due ON roka_tasks.task (name, at, id) WHERE NOT stopped;

ALTER TABLE roka_tasks.task
  ADD COLUMN key   text,        -- of one kind there is one with a key: whoever puts it in again has that one do
  ADD COLUMN doing boolean NOT NULL DEFAULT false, -- somebody does it, and `at` is until when it is his
  ADD COLUMN again timestamptz; -- put in again while it was done: it is done once more, then
CREATE UNIQUE INDEX task_key ON roka_tasks.task (name, key) WHERE key IS NOT NULL;

-- The rounds stand by themselves now (roka.round).
DELETE FROM roka_tasks.task WHERE name = 'roka.round';
