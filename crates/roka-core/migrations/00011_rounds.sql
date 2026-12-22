-- A round is done where it stands, not as a task: one row for each, however often it fails.
ALTER TABLE roka.round
  ADD COLUMN until  timestamptz,               -- while an instance does it: until when it is its
  ADD COLUMN tries  bigint NOT NULL DEFAULT 0, -- so often taken up since it last went well, or since it was let be until its next time
  ADD COLUMN silent bigint NOT NULL DEFAULT 0, -- so often taken up without a word of how it went: what ends the program says none
  ADD COLUMN failed text,                      -- why, the last time
  ADD COLUMN since  timestamptz;               -- since when it has not gone well
