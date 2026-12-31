-- What is in each role goes by a mark as the rest does. The number it went by until now came again where the database was brought back to
-- what it was before: what stood in memory was then taken for what stands here.
ALTER TABLE roka.in_memory ADD COLUMN roles uuid NOT NULL DEFAULT gen_random_uuid();
