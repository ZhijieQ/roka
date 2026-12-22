-- Two who edit a product at once: the second is told that it changed meanwhile.
ALTER TABLE shop.products ADD COLUMN version bigint NOT NULL DEFAULT 1;
