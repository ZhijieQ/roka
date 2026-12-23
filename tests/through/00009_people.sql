-- Known by a number that is kept sealed, no two by the same (sealed.rs).
CREATE TABLE through.person (
  id            uuid PRIMARY KEY,
  name          text NOT NULL,
  passport      bytea,
  passport_mark bytea UNIQUE,
  CHECK ((passport IS NULL) = (passport_mark IS NULL))
);
