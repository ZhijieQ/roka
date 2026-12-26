-- Who did which step of a record, where two steps are kept apart (Resource::apart): written with what he did, by his account and by
-- that of whom he did it for. It does not go with the audit, which is kept for so many days: only with the record.
CREATE TABLE roka.step (
  kind       text NOT NULL,
  record_id  uuid NOT NULL,
  step       text NOT NULL, -- the name of the operation; `made`: that the record was made
  account_id uuid NOT NULL,
  PRIMARY KEY (kind, record_id, step, account_id)
);
