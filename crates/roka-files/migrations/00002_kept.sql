-- Whether the system made or fetched it itself (keep): only such a file the system may attach; what somebody sent, only he does.
ALTER TABLE roka_files.file ADD COLUMN kept boolean NOT NULL DEFAULT false;
