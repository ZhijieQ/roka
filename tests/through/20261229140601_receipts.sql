CREATE TABLE through.receipt (
  id       uuid PRIMARY KEY,
  their_no text NOT NULL,
  lot      text,
  kind     text NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX receipt_their_no ON through.receipt (roka.serial(their_no));
CREATE INDEX receipt_lot ON through.receipt (roka.serial(lot), id);
CREATE INDEX receipt_search ON through.receipt USING gin (roka.letter_pairs(coalesce(roka.serial(their_no), '') || ' ' || coalesce(roka.serial(lot), '')));
