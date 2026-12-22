-- A place may have its own calendar: a day filled in for it counts there and in what is within it, before what is filled in for
-- all.
ALTER TABLE roka.work_day DROP CONSTRAINT work_day_pkey;
ALTER TABLE roka.work_day ADD COLUMN place_kind text, ADD COLUMN place_id uuid,
  ADD CHECK ((place_kind IS NULL) = (place_id IS NULL)),
  ADD UNIQUE NULLS NOT DISTINCT (day, place_kind, place_id);
