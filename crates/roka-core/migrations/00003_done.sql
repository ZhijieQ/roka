-- Who did a step, and when, is told with the record where its kind says so (Operation::signed). Of what was kept before this nobody knows
-- when it was, nor who stood in for whom: it keeps two steps apart as ever, and is not told.
ALTER TABLE roka.step
  ADD COLUMN acting_id uuid, -- who did it, where he stood in for somebody: in his own row too, which then tells nobody anything
  ADD COLUMN at timestamptz; -- none: nobody knows; a migration that says who did what before says it where it is known
