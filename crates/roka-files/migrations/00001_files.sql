CREATE SCHEMA roka_files;

-- What people send. Until it is attached to a record only who sent it sees it; after that, whoever sees the record.
CREATE TABLE roka_files.file (
  id         uuid PRIMARY KEY,
  name       text NOT NULL CHECK (length(name) BETWEEN 1 AND 200),
  type       text NOT NULL, -- what its first bytes say it is
  size       bigint,        -- none: it is still coming, or never came whole
  width      integer,       -- of a picture
  height     integer,
  small      text,          -- the type of the small one of a picture, where it has one
  sent_by    uuid NOT NULL,
  sent_at    timestamptz NOT NULL,
  kind       text,          -- of the record it is attached to
  record_id  uuid,
  CHECK ((kind IS NULL) = (record_id IS NULL)),
  CHECK (record_id IS NULL OR size IS NOT NULL)
);
CREATE INDEX file_loose ON roka_files.file (sent_at) WHERE record_id IS NULL;
CREATE INDEX file_record ON roka_files.file (kind, record_id) WHERE record_id IS NOT NULL;
