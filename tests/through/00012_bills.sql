-- Bills paid in several payments, and the crates sent off once they are (whenever.rs).
CREATE TABLE through.bill (
  id     uuid PRIMARY KEY,
  owed   bigint NOT NULL,
  state  text NOT NULL,
  told   text,
  paid   bigint NOT NULL DEFAULT 0
);
CREATE TABLE through.bill_line (
  bill_id uuid NOT NULL REFERENCES through.bill ON DELETE CASCADE,
  nth     integer NOT NULL,
  done    boolean NOT NULL,
  PRIMARY KEY (bill_id, nth)
);
CREATE TABLE through.payment (
  id      uuid PRIMARY KEY,
  bill_id uuid NOT NULL REFERENCES through.bill,
  amount  bigint NOT NULL
);
CREATE INDEX ON through.payment (bill_id);
CREATE TABLE through.crate (
  id      uuid PRIMARY KEY,
  bill_id uuid NOT NULL REFERENCES through.bill,
  sent    bigint NOT NULL DEFAULT 0,
  broken  boolean NOT NULL DEFAULT false
);
CREATE INDEX ON through.crate (bill_id);
