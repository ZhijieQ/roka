-- Seats of whom only the end of a transaction says whether two have the same (tried.rs).
CREATE TABLE through.seat (id uuid PRIMARY KEY, nth integer NOT NULL, UNIQUE (nth) DEFERRABLE INITIALLY DEFERRED);
