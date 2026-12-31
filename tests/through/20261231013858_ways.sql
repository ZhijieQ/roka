CREATE TABLE through.hall_way (
  hall_id   uuid PRIMARY KEY REFERENCES through.hall ON DELETE CASCADE,
  within_id uuid NOT NULL REFERENCES through.hall
);
CREATE INDEX hall_way_within ON through.hall_way (within_id);
CREATE VIEW through.hall_seen AS SELECT id, within_id FROM through.hall;
CREATE VIEW public.hall_ways AS SELECT hall_id, within_id FROM through.hall_way;
