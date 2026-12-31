CREATE INDEX goods_state_due ON through.goods (state, due_at DESC, id DESC);
CREATE INDEX goods_cost_due_amount ON through.goods (cost, due_at, amount, id);
