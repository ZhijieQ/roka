ALTER TABLE roka_tasks.task ADD COLUMN turn bigint NOT NULL DEFAULT 0;
ALTER TABLE roka_tasks.task ALTER COLUMN turn SET DEFAULT roka.outside_turn();
ALTER TABLE roka_tasks.batch ADD COLUMN turn bigint NOT NULL DEFAULT 0;
ALTER TABLE roka_tasks.batch ALTER COLUMN turn SET DEFAULT roka.outside_turn();
