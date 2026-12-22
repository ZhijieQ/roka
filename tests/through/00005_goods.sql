-- Goods in halls that are within each other, with their lots: opened, counted, locked and made by what is known of them (which.rs).
CREATE TABLE through.hall (id uuid PRIMARY KEY, within_id uuid REFERENCES through.hall, name text NOT NULL);
CREATE INDEX hall_within ON through.hall (within_id);
CREATE TABLE through.goods (
  id             uuid PRIMARY KEY,
  hall_id        uuid NOT NULL REFERENCES through.hall,
  code           text NOT NULL,
  state          text NOT NULL CHECK (state IN ('open', 'sold', 'gone')),
  amount         integer NOT NULL,
  price          bigint,
  price_currency text,
  due_at         timestamptz,
  cost           integer,
  version        bigint NOT NULL,
  UNIQUE (hall_id, code)
);
CREATE INDEX goods_amount ON through.goods (amount, id);
CREATE INDEX goods_price ON through.goods (price_currency, price, id);
CREATE INDEX goods_due ON through.goods (due_at, id) WHERE due_at IS NOT NULL;
CREATE INDEX goods_code ON through.goods USING gin (roka.letter_pairs(code));
CREATE TABLE through.lot (
  goods_id uuid NOT NULL REFERENCES through.goods ON DELETE CASCADE,
  nth      integer NOT NULL,
  maker    text NOT NULL,
  PRIMARY KEY (goods_id, nth)
);
CREATE INDEX lot_maker ON through.lot (maker);
CREATE TABLE through.tick (name text PRIMARY KEY, n integer NOT NULL);
