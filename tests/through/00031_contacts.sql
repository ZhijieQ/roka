-- Both may be empty, and a list searches both.
CREATE TABLE through.contact (
  id   uuid PRIMARY KEY,
  name text,
  town text
);
CREATE INDEX contact_search ON through.contact USING gin (roka.letter_pairs(coalesce(name, '') || ' ' || coalesce(town, '')));
