CREATE SCHEMA roka_streams;

-- What is to be told to others, written down with what it tells of, until it is carried over.
CREATE TABLE roka_streams.said (
  id    bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  topic text NOT NULL,
  key   text NOT NULL, -- those with the same key stay in their order
  mark  uuid NOT NULL, -- goes along: who has heard it twice knows by it
  body  jsonb NOT NULL
);
-- Who does what only one program does at a time: carries over, or reads one part of a topic.
CREATE TABLE roka_streams.turn (
  name  text PRIMARY KEY,
  by    uuid NOT NULL,
  until timestamptz NOT NULL
);
-- How far each group has read each part of a topic.
CREATE TABLE roka_streams.place (
  topic text NOT NULL,
  part  integer NOT NULL,
  grp   text NOT NULL,
  next  bigint NOT NULL,
  PRIMARY KEY (topic, part, grp)
);
-- What was heard lately, by its mark.
CREATE TABLE roka_streams.heard (
  topic text NOT NULL,
  grp   text NOT NULL,
  mark  text NOT NULL,
  at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (topic, grp, mark)
);
CREATE INDEX heard_at ON roka_streams.heard (at);
-- What went wrong each time: put aside for somebody to look at, so that what comes after it goes on.
CREATE TABLE roka_streams.aside (
  id    uuid PRIMARY KEY,
  topic text NOT NULL,
  grp   text NOT NULL,
  mark  text,
  key   text NOT NULL,
  body  bytea NOT NULL,
  why   text NOT NULL,
  since timestamptz NOT NULL,
  again timestamptz -- somebody wants it tried again
);

