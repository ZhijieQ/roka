CREATE TABLE through.sheet (
  id             uuid PRIMARY KEY,
  owner_id       uuid NOT NULL,
  no             text NOT NULL,
  party          text NOT NULL,
  due_on         date,
  total          bigint NOT NULL,
  total_currency text NOT NULL,
  note           text
);
CREATE INDEX ON through.sheet (owner_id);
CREATE INDEX ON through.sheet (roka.serial(no), id);
CREATE INDEX ON through.sheet (party, id);
CREATE INDEX ON through.sheet (due_on, id);
CREATE INDEX ON through.sheet (total_currency, total, id);
CREATE INDEX ON through.sheet (note, id);
CREATE INDEX ON through.sheet USING gin (roka.letter_pairs(note));
CREATE INDEX ON through.sheet USING gin (roka.letter_pairs(coalesce(roka.serial(no), '') || ' ' || coalesce(party, '')));
CREATE TABLE through.sheet_turn (
  id       uuid PRIMARY KEY,
  sheet_id uuid NOT NULL REFERENCES through.sheet,
  title    text NOT NULL
);
CREATE INDEX ON through.sheet_turn (sheet_id, id);
CREATE INDEX ON through.sheet_turn USING gin (roka.letter_pairs(title));
CREATE TABLE through.sheet_mention (
  id       uuid PRIMARY KEY,
  sheet_id uuid REFERENCES through.sheet,
  to_id    uuid NOT NULL,
  title    text NOT NULL
);
CREATE INDEX ON through.sheet_mention (sheet_id);
CREATE INDEX ON through.sheet_mention (to_id);
