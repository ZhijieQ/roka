CREATE TABLE through.sack (id uuid PRIMARY KEY, code text NOT NULL UNIQUE, weight numeric NOT NULL);
CREATE INDEX sack_weight ON through.sack (weight, id);
