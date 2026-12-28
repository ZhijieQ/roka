ALTER TABLE roka_hooks.delivery ADD COLUMN turn bigint NOT NULL DEFAULT 0;
ALTER TABLE roka_hooks.delivery ALTER COLUMN turn SET DEFAULT roka.outside_turn();
