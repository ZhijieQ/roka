-- That one gathering waits, and one alone, is kept by the task itself now: by its key.
UPDATE roka_tasks.task t SET key = (input->>'account') || ' ' || (input->>'channel') || ' ' || (input->>'kind')
WHERE name = 'notices.gather' AND id = (SELECT max(id) FROM roka_tasks.task o WHERE o.name = t.name AND o.input = t.input);
DELETE FROM roka_tasks.task WHERE name = 'notices.gather' AND key IS NULL;
DROP TABLE roka_notices.gathering;
