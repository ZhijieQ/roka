-- Since when what its sender put into the bucket is being looked at: by one at a time.
ALTER TABLE roka_files.file ADD COLUMN looked_at timestamptz;
