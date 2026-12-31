CREATE TABLE through.ribbon (
  id      uuid PRIMARY KEY,
  gift_id uuid NOT NULL REFERENCES through.gift,
  wish_id uuid NOT NULL REFERENCES through.wish
);
CREATE INDEX ribbon_gift ON through.ribbon (gift_id);
CREATE INDEX ribbon_wish ON through.ribbon (wish_id);
