-- What the system watches of itself: how each thing was when it was last looked at.
CREATE TABLE roka.watched (
  name  text PRIMARY KEY,
  at    timestamptz NOT NULL,
  state text NOT NULL CHECK (state IN ('well', 'wrong', 'nothing', 'unseen')),
  says  jsonb -- how it stands, or why there is nothing to be looked at: a key of the words, and what goes in
);

-- What is wrong, or was a moment ago. It stays a day after it was told last, so that the same is not told again.
CREATE TABLE roka.trouble (
  name    text NOT NULL,        -- what is watched
  which   text NOT NULL,
  says    jsonb NOT NULL,
  why     text,                 -- in the words of the program
  since   timestamptz NOT NULL,
  first   timestamptz NOT NULL, -- seen from then on without a break
  told_at timestamptz,          -- the last time; none: not yet
  calm_at timestamptz,          -- not seen any more since then
  over_at timestamptz,          -- when it was told that all is well again
  again   boolean NOT NULL,     -- it came back after that
  unsaid  boolean NOT NULL,     -- nothing is said when it is over
  PRIMARY KEY (name, which)
);

-- How much was left on each disk, once an hour, by which it is known when it will be full.
CREATE TABLE roka.room (
  disk    text NOT NULL,
  at      timestamptz NOT NULL,
  free    bigint NOT NULL,
  PRIMARY KEY (disk, at)
);

-- How many requests were answered, and how many with 5xx: a line from each instance now and then, kept for some minutes.
CREATE TABLE roka.answered (
  at     timestamptz NOT NULL,
  n      bigint NOT NULL,
  failed bigint NOT NULL
);
CREATE INDEX ON roka.answered (at);

-- How the sign of life went that is sent out.
CREATE TABLE roka.sign_of_life (
  one     boolean PRIMARY KEY DEFAULT true CHECK (one),
  at      timestamptz NOT NULL, -- the last try
  went    timestamptz,          -- the last that got through
  failing timestamptz,          -- none has since
  why     text
);
