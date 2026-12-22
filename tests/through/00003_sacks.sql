-- Something weighed exactly, with a code of its own (weighed.rs).
CREATE TABLE through.sack (id uuid PRIMARY KEY, code text NOT NULL UNIQUE, weight numeric NOT NULL);
CREATE INDEX sack_weight ON through.sack (weight, id);
