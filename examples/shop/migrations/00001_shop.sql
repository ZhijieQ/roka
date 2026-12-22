CREATE SCHEMA shop;

CREATE TABLE shop.stores (
  id        uuid PRIMARY KEY,
  name      text NOT NULL,
  opened_at timestamptz NOT NULL
);
CREATE INDEX stores_name ON shop.stores (name, id);
CREATE INDEX stores_search ON shop.stores USING gin (roka.letter_pairs(name));

CREATE TABLE shop.products (
  id             uuid PRIMARY KEY,
  store_id       uuid NOT NULL REFERENCES shop.stores,
  name           text NOT NULL,
  price          bigint NOT NULL CHECK (price > 0), -- in the smallest unit of the currency
  price_currency text NOT NULL,
  stock          integer NOT NULL CHECK (stock >= 0),
  published      boolean NOT NULL,
  photo_id       uuid REFERENCES roka_files.file,
  cost           bigint,
  cost_currency  text,
  CHECK ((cost IS NULL) = (cost_currency IS NULL))
);
CREATE INDEX products_store ON shop.products (store_id, id);
CREATE INDEX products_name ON shop.products (name, id);
CREATE INDEX products_price ON shop.products (price_currency, price, id);
CREATE INDEX products_search ON shop.products USING gin (roka.letter_pairs(name));

CREATE TABLE shop.customers (
  id      uuid PRIMARY KEY REFERENCES roka_accounts.account,
  name    text NOT NULL,
  address text NOT NULL
);

CREATE TABLE shop.orders (
  id             uuid PRIMARY KEY,
  customer_id    uuid NOT NULL REFERENCES roka_accounts.account,
  store_id       uuid NOT NULL REFERENCES shop.stores,
  status         text NOT NULL CHECK (status IN ('placed', 'cancelled', 'paid', 'refunded')),
  total          bigint NOT NULL,
  total_currency text NOT NULL,
  placed_at      timestamptz NOT NULL,
  paid_at        timestamptz,
  address        text NOT NULL,
  phone          bytea -- sealed
);
CREATE INDEX orders_customer ON shop.orders (customer_id, id);
CREATE INDEX orders_store ON shop.orders (store_id, id);
CREATE INDEX orders_placed ON shop.orders (placed_at, id);

CREATE TABLE shop.order_lines (
  order_id       uuid NOT NULL REFERENCES shop.orders ON DELETE CASCADE,
  product_id     uuid NOT NULL REFERENCES shop.products,
  quantity       integer NOT NULL CHECK (quantity > 0),
  price          bigint NOT NULL,
  price_currency text NOT NULL,
  PRIMARY KEY (order_id, product_id)
);
