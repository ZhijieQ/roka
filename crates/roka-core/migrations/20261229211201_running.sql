-- Numbers of a segment that may skip (tx.running_number): the last that was given of each. They are not in roka.numbering: whoever numbers
-- without gaps holds his row there until his transaction ends, and here nobody waits for a transaction. The row is written over and over,
-- so its page has room for the next.
CREATE TABLE roka.running (
  name    text NOT NULL,
  segment text NOT NULL,
  last    bigint NOT NULL CHECK (last >= 0),
  PRIMARY KEY (name, segment)
) WITH (fillfactor = 50);

-- For a migration of a system that counted a segment another way before: it goes on after `p_last`, never back.
CREATE FUNCTION roka.running_start(p_numbering text, p_segment text, p_last bigint) RETURNS void
LANGUAGE sql AS $$
  INSERT INTO roka.running (name, segment, last) VALUES (p_numbering, p_segment, p_last)
  ON CONFLICT (name, segment) DO UPDATE SET last = GREATEST(roka.running.last, excluded.last)
$$;
