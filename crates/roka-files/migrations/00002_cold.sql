-- Where the bytes of a file are, once there is a second place for those of old records. None: where all are kept.
ALTER TABLE roka_files.file ADD COLUMN cold text
  CHECK (cold IN ('comes', 'there', 'leaves')); -- read there while the first is still here; only there; read here again while that is still there
ALTER TABLE roka_files.file ADD CONSTRAINT file_cold_is_kept CHECK (cold IS NULL OR size IS NOT NULL);
CREATE INDEX file_cold ON roka_files.file (cold) WHERE cold IS NOT NULL;
