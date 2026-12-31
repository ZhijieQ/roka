CREATE TABLE through.loan_word (
  loan_id    uuid NOT NULL REFERENCES through.loan,
  account_id uuid NOT NULL,
  given      boolean NOT NULL DEFAULT false,
  PRIMARY KEY (loan_id, account_id)
);
CREATE INDEX ON through.loan_word (account_id);
CREATE INDEX ON through.task (state);
