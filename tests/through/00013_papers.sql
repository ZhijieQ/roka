-- Papers that wait for those whose turn it is (waiting.rs).
CREATE TABLE through.paper (
  id       uuid PRIMARY KEY,
  owner_id uuid NOT NULL,
  state    text NOT NULL,
  scanned  boolean NOT NULL DEFAULT true
);
CREATE INDEX ON through.paper (owner_id);
CREATE TABLE through.turn (
  id         uuid PRIMARY KEY,
  paper_id   uuid NOT NULL REFERENCES through.paper,
  account_id uuid NOT NULL,
  over       boolean NOT NULL DEFAULT false
);
CREATE INDEX ON through.turn (paper_id);
CREATE INDEX ON through.turn (account_id, over);
-- Who takes the turns of whom, for a while.
CREATE TABLE through.deputy (
  for_id uuid NOT NULL,
  by_id  uuid NOT NULL,
  until  timestamptz NOT NULL,
  PRIMARY KEY (by_id, for_id)
);
