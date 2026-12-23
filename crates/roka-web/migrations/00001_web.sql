CREATE SCHEMA roka_web;

-- When each caller last asked for a route that is asked for only so often (Route::at_most): as many moments as the route lets him,
-- the oldest first. One row a caller and route, however often he asks.
CREATE TABLE roka_web.asked (
  route text NOT NULL,
  who   text NOT NULL, -- an account, a key, or the network of who is not signed in
  times timestamptz[] NOT NULL,
  until timestamptz NOT NULL, -- none of them counts any more
  PRIMARY KEY (route, who)
);
CREATE INDEX asked_until ON roka_web.asked (until);
