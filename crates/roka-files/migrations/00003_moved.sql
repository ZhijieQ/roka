-- What was copied from one place files are kept in to another, and read there again whole, until the first is cleared.
CREATE TABLE roka_files.moved (
  move   uuid NOT NULL,   -- which one: the place it goes to has this too, so that another in its stead is known
  name   text NOT NULL,
  as_was text NOT NULL,   -- what the first place said of it as it was copied: once it is written anew that is another
  size   bigint NOT NULL,
  PRIMARY KEY (move, name)
);
