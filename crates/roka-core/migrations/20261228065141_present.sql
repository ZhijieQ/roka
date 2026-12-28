-- Who has which record open just now (GET /api/present). A row holds until it is said again, a minute at most: it is no data, and may be
-- gone after a crash.
CREATE UNLOGGED TABLE roka.present (
  kind       text NOT NULL,
  record_id  uuid NOT NULL,
  account_id uuid NOT NULL,
  page       uuid NOT NULL, -- one of his pages: he may have several open
  field      text,          -- the field he is at
  since      timestamptz NOT NULL,
  moved      timestamptz NOT NULL, -- since when he is at that field
  until      timestamptz NOT NULL,
  PRIMARY KEY (kind, record_id, account_id, page)
);
CREATE INDEX present_page ON roka.present (account_id, page);
CREATE INDEX present_until ON roka.present (until);
