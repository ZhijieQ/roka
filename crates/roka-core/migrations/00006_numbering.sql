-- Numberings without gaps (tx.next_number): the last number given of each, as what gave it was committed.
CREATE TABLE roka.numbering (
  name text PRIMARY KEY,
  last bigint NOT NULL CHECK (last >= 0)
);

-- For a migration of a system that counted a numbering itself before: it goes on after `last`, never back.
CREATE FUNCTION roka.numbering_start(numbering text, last bigint) RETURNS void
LANGUAGE sql AS $$
  INSERT INTO roka.numbering (name, last) VALUES (numbering, last)
  ON CONFLICT (name) DO UPDATE SET last = GREATEST(roka.numbering.last, excluded.last)
$$;
