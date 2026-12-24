-- Errands done for clients by helpers: records that name others, which not everybody sees (labels.rs).
CREATE TABLE through.client (
  id     uuid PRIMARY KEY,
  branch uuid NOT NULL,
  code   text NOT NULL UNIQUE,
  name   text NOT NULL
);
CREATE TABLE through.helper (id uuid PRIMARY KEY, branch uuid NOT NULL, name text NOT NULL);
CREATE TABLE through.errand (
  id      uuid PRIMARY KEY,
  branch  uuid NOT NULL,
  client  uuid NOT NULL REFERENCES through.client,
  helper  uuid REFERENCES through.helper,
  what    text NOT NULL,
  version bigint NOT NULL
);
CREATE INDEX errand_client ON through.errand (client, id);
CREATE INDEX errand_helper ON through.errand (helper, id);
CREATE INDEX errand_branch ON through.errand (branch, id);
CREATE TABLE through.stop (
  errand_id uuid NOT NULL REFERENCES through.errand ON DELETE CASCADE,
  nth       integer NOT NULL,
  whom      uuid NOT NULL REFERENCES through.client,
  PRIMARY KEY (errand_id, nth)
);
CREATE INDEX stop_client ON through.stop (whom);
