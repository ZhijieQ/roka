-- What lists are put into groups by (ordered.rs, which.rs).
CREATE INDEX goods_state ON through.goods (state, id);
CREATE INDEX goods_cost ON through.goods (cost, id);
