-- no transaction
-- Those that are not paid yet, the oldest first, are found without going through all that were.
CREATE INDEX CONCURRENTLY IF NOT EXISTS orders_status ON shop.orders (status, placed_at, id);
