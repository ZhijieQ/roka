-- Who holds what is kept in the memory of every instance too: whoever judges whether anybody else may do something goes by it.
ALTER TABLE roka.in_memory ADD COLUMN rights uuid NOT NULL DEFAULT gen_random_uuid();
