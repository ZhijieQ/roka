-- Wishes that somebody in their hall passes, and another where nobody is who may (nobody.rs).
CREATE TABLE through.wish (
  id      uuid PRIMARY KEY,
  hall_id uuid NOT NULL REFERENCES through.hall,
  made_by uuid NOT NULL,
  passed  boolean NOT NULL DEFAULT false
);
CREATE INDEX wish_hall ON through.wish (hall_id);
CREATE INDEX wish_passed ON through.wish (passed);
