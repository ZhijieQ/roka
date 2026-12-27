-- Wishes that somebody in their hall passes, and another where nobody is who may (nobody.rs).
CREATE TABLE through.wish (
  id      uuid PRIMARY KEY,
  hall_id uuid NOT NULL REFERENCES through.hall,
  made_by uuid NOT NULL,
  passed  boolean NOT NULL DEFAULT false
);
CREATE INDEX wish_hall ON through.wish (hall_id);
CREATE INDEX wish_passed ON through.wish (passed);
-- What is got for a wish: who may get it is asked of the wish it names, for it lies in no hall itself (nobody.rs).
CREATE TABLE through.gift (
  id      uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  wish_id uuid NOT NULL REFERENCES through.wish,
  got     boolean NOT NULL DEFAULT false
);
CREATE INDEX gift_wish ON through.gift (wish_id);
CREATE INDEX gift_got ON through.gift (got);
