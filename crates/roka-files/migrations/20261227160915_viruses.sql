-- What a scanner found of a file, or is still to find; none: it may be had.
ALTER TABLE roka_files.file
  ADD COLUMN held       text CHECK (held IN ('checking', 'virus', 'not_checked')),
  ADD COLUMN held_by    text,                           -- what the virus is called, or why it could not be looked at
  ADD COLUMN emptied_at timestamptz,                    -- its bytes were taken away, and the row stays
  ADD COLUMN outside    boolean NOT NULL DEFAULT false; -- the system fetched it, and did not make it
CREATE INDEX file_held ON roka_files.file (held, id) WHERE held IS NOT NULL;

-- Which files a scanner looks at, and when; none of one it was never to look at.
CREATE TABLE roka_files.look (
  file       uuid PRIMARY KEY REFERENCES roka_files.file ON DELETE CASCADE,
  turn       smallint NOT NULL CHECK (turn BETWEEN 0 AND 3), -- 0 just came, 1 asked for by a person, 2 once more, 3 was there before
  large      boolean NOT NULL,
  due        timestamptz,                    -- none: it was looked at
  until      timestamptz,                    -- somebody is at it, and nobody else until then
  tries      smallint NOT NULL DEFAULT 0,    -- so often the scanner broke off at it
  came       timestamptz NOT NULL,           -- the file
  since      timestamptz NOT NULL,           -- it stands where it stands
  opened_at  timestamptz,                    -- it could be had from then on, for the first time
  passed_at  timestamptz,
  signatures timestamptz,                    -- the day of those it passed
  again_at   timestamptz,                    -- it is looked at once more, with newer ones
  given      boolean NOT NULL DEFAULT false, -- a person let it through
  watched    timestamptz,                    -- whoever sent it waits until then for what comes of it
  empties    boolean NOT NULL DEFAULT false  -- its bytes are being taken away
);
CREATE INDEX look_due ON roka_files.look (large, turn, due, file DESC) WHERE due IS NOT NULL;
CREATE INDEX look_again ON roka_files.look (again_at) WHERE again_at IS NOT NULL;
CREATE INDEX look_empties ON roka_files.look (file) WHERE empties;

-- How the scanner is, as it was last looked at.
CREATE TABLE roka_files.scanner (
  one             boolean PRIMARY KEY DEFAULT true CHECK (one),
  looked_at       timestamptz,
  wrong           text,        -- why nothing it says counts; none: it does
  since           timestamptz, -- it is wrong
  told_at         timestamptz, -- people were told that it is
  version         text,
  signatures      timestamptz,
  signatures_told timestamptz, -- the day of those that people were told to be old
  old_from        uuid,        -- of the files that were there before, those down to here were put in
  old_cold        boolean NOT NULL DEFAULT false, -- and those in the second place after all others
  old_done        boolean NOT NULL DEFAULT false
);
INSERT INTO roka_files.scanner DEFAULT VALUES;

-- When people were last told of a virus in what one person sends.
CREATE TABLE roka_files.virus_told (
  account_id uuid PRIMARY KEY,
  at         timestamptz NOT NULL
);
