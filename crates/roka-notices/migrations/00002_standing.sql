-- What people are reminded of, as the round that looks every minute has found it: since when it holds. Whom it is for is nowhere: that is
-- worked out whenever somebody asks.
CREATE TABLE roka_notices.standing (
  reminder  text NOT NULL,
  record_id uuid NOT NULL,
  since     timestamptz NOT NULL,
  raises_at timestamptz, -- from when on it is for others too, if for any
  told_at   timestamptz, -- when it was told outside of the system last
  again_at  timestamptz, -- when it is to be told there again, if ever
  PRIMARY KEY (reminder, record_id)
);
