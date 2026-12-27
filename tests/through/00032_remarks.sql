-- Remarks beside crates and shelves, two kinds in one table, and the marks that go with those under a crate (beside.rs).
CREATE TABLE through.chest (
  id       uuid PRIMARY KEY,
  owner_id uuid NOT NULL,
  name     text NOT NULL
);
CREATE INDEX ON through.chest (owner_id);
CREATE TABLE through.shelf (
  id   uuid PRIMARY KEY,
  name text NOT NULL
);
CREATE TABLE through.aside (
  id        uuid PRIMARY KEY,
  under     text NOT NULL,
  record_id uuid NOT NULL,
  by_whom   uuid NOT NULL,
  text      text NOT NULL
);
CREATE INDEX ON through.aside (record_id);
CREATE INDEX ON through.aside (by_whom);
CREATE TABLE through.mark (
  id        uuid PRIMARY KEY,
  remark_id uuid NOT NULL
);
CREATE INDEX ON through.mark (remark_id);
CREATE TABLE through.reading (
  kind       text NOT NULL,
  record_id  uuid NOT NULL,
  account_id uuid NOT NULL
);
CREATE INDEX ON through.reading (record_id);
