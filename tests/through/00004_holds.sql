-- How much a sack holds, and of what: a quantity is two columns.
ALTER TABLE through.sack
  ADD COLUMN holds numeric,
  ADD COLUMN holds_unit text,
  ADD CONSTRAINT sack_holds CHECK ((holds IS NULL) = (holds_unit IS NULL));
CREATE INDEX sack_holds ON through.sack (holds_unit, holds, id);
