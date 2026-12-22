-- Numberings without gaps run on per segment (a year, a company…; '' where there is none): tx.gapless_number.
ALTER TABLE roka.numbering ADD COLUMN segment text NOT NULL DEFAULT '';
ALTER TABLE roka.numbering DROP CONSTRAINT numbering_pkey;
ALTER TABLE roka.numbering ADD PRIMARY KEY (name, segment);

-- For a migration of a system that counted a numbering itself before: it goes on after `p_last`, never back.
CREATE FUNCTION roka.numbering_start(p_numbering text, p_segment text, p_last bigint) RETURNS void
LANGUAGE sql AS $$
  INSERT INTO roka.numbering (name, segment, last) VALUES (p_numbering, p_segment, p_last)
  ON CONFLICT (name, segment) DO UPDATE SET last = GREATEST(roka.numbering.last, excluded.last)
$$;
-- The form without a segment stays for the migrations systems wrote with it, which run on every new database after this one:
-- it is the numbering without segments ('').
CREATE OR REPLACE FUNCTION roka.numbering_start(numbering text, last bigint) RETURNS void
LANGUAGE sql AS $$
  SELECT roka.numbering_start(numbering, '', last)
$$;

-- For a migration that moves a numbering to a sequence of its module (tx.sequence_number): the last number it gave in any
-- segment, 0 where it gave none, to go on after.
CREATE FUNCTION roka.numbering_last(p_numbering text) RETURNS bigint
LANGUAGE sql STABLE AS $$
  SELECT coalesce(max(n.last), 0) FROM roka.numbering n WHERE n.name = p_numbering
$$;
