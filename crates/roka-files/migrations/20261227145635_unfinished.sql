-- A file that comes in parts, until it is put together.
ALTER TABLE roka_files.file
  ADD COLUMN said   bigint CHECK (said > 0),                  -- how large it is to be, as whoever sends it says
  ADD COLUMN mark   text CHECK (length(mark) BETWEEN 1 AND 200), -- what he knows it by, to go on with it
  ADD COLUMN upload text;                                     -- what the bucket calls its parts; none in a folder
ALTER TABLE roka_files.file ADD CONSTRAINT file_unfinished_is_marked
  CHECK ((said IS NULL) = (mark IS NULL) AND (said IS NULL OR size IS NULL) AND (upload IS NULL OR said IS NOT NULL));
CREATE UNIQUE INDEX file_unfinished ON roka_files.file (sent_by, mark, said) WHERE said IS NOT NULL AND NOT goes;
