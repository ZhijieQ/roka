ALTER TABLE roka_streams.said ADD COLUMN turn bigint NOT NULL DEFAULT 0;
ALTER TABLE roka_streams.said ALTER COLUMN turn SET DEFAULT roka.outside_turn();
