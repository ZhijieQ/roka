-- Until when it is whoever took it up's; none: nobody does it. When it is due stands as it was: taken up, it only leaves the index of
-- what is due.
-- Whose it is is said by `hold`, another each time it is taken up: `tries` may come to the same twice, where the database ended before a
-- taking was on its disk and the program that has it did not.
ALTER TABLE roka_tasks.task ADD COLUMN until timestamptz, ADD COLUMN hold uuid;
UPDATE roka_tasks.task SET until = at, at = least(at, now()) WHERE doing;
DROP INDEX roka_tasks.task_due, roka_tasks.task_doing;
ALTER TABLE roka_tasks.task DROP COLUMN doing;
CREATE INDEX task_due ON roka_tasks.task (name, at, id) WHERE NOT stopped AND until IS NULL;
CREATE INDEX task_doing ON roka_tasks.task (name, until) WHERE until IS NOT NULL AND NOT stopped;
-- Each is a row that comes and goes: what is left of them is cleared away soon, however many wait.
ALTER TABLE roka_tasks.task SET (autovacuum_vacuum_scale_factor = 0.01, autovacuum_vacuum_threshold = 1000, autovacuum_vacuum_cost_delay = 0);
