-- What points at a lot (Part::KEY, which.rs).
CREATE TABLE through.lot_sent (
  goods_id uuid NOT NULL,
  nth      integer NOT NULL,
  FOREIGN KEY (goods_id, nth) REFERENCES through.lot
);
CREATE INDEX lot_sent_lot ON through.lot_sent (goods_id, nth);
-- Known by an exact number, and none at the time of another (which.rs).
CREATE TABLE through.bin (
  id      uuid PRIMARY KEY,
  size    numeric NOT NULL UNIQUE,
  from_at timestamptz NOT NULL,
  to_at   timestamptz NOT NULL,
  EXCLUDE USING gist (tstzrange(from_at, to_at) WITH &&)
);
