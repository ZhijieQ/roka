-- Of what stopped the module it belongs to is told, once for each reason and day: for which it was told last (the code; empty where the program
-- went wrong), and when.
ALTER TABLE roka_hooks.received
  ADD COLUMN told_of text,
  ADD COLUMN told_at timestamptz;
