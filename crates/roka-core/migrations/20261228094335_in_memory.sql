-- What every instance keeps whole in its memory has a mark here. Whoever alters it has the mark become another in the same transaction,
-- and every request goes by the marks that stand here: what is in memory under another is read anew before anything is answered by it.
-- A mark is never the same twice, also where the database was brought back to what it was before.
CREATE TABLE roka.in_memory (
  bounds    uuid NOT NULL DEFAULT gen_random_uuid(),
  places    uuid NOT NULL DEFAULT gen_random_uuid(),
  settings  uuid NOT NULL DEFAULT gen_random_uuid(),
  work_days uuid NOT NULL DEFAULT gen_random_uuid()
);
CREATE UNIQUE INDEX in_memory_one ON roka.in_memory ((true));
INSERT INTO roka.in_memory DEFAULT VALUES;

-- For a migration of a module that puts places within others.
CREATE FUNCTION roka.places_moved() RETURNS void LANGUAGE sql AS $$ UPDATE roka.in_memory SET places = gen_random_uuid() $$;
