-- What the pages remember for somebody wherever he sits, by the names they gave it. What is in it they alone know.
CREATE TABLE roka_accounts.kept (
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  name       text NOT NULL,
  value      jsonb NOT NULL,
  at         timestamptz NOT NULL,
  PRIMARY KEY (account_id, name)
);
