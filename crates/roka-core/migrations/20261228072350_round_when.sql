-- When a round is done, as a person who runs the system chose it; none: as the program has it. Each instance reads it as it takes the
-- round up, so all go by the same.
ALTER TABLE roka.round ADD COLUMN chosen jsonb;
