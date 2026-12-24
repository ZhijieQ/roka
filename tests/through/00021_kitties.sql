-- Kitties money is taken from: what a refusal tells besides its code (telling.rs).
CREATE TABLE through.kitty (
  id            uuid PRIMARY KEY,
  branch        uuid NOT NULL,
  shut          boolean NOT NULL DEFAULT false,
  left_over     bigint NOT NULL,
  left_over_currency text NOT NULL,
  -- How much whoever keeps it wants to stay in it.
  floor         integer
);
CREATE TABLE through.taking (
  id       uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  kitty_id uuid NOT NULL REFERENCES through.kitty,
  amount   integer NOT NULL
);
CREATE INDEX taking_kitty ON through.taking (kitty_id);
