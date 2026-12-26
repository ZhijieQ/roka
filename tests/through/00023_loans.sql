-- Loans that one makes, another approves and a third pays out (apart.rs), and those that wait for one of them (reminded.rs).
CREATE TABLE through.loan (
  id         uuid PRIMARY KEY,
  owner_id   uuid,
  office_id  uuid NOT NULL,
  state      text NOT NULL,
  amount     bigint NOT NULL,
  note       text NOT NULL DEFAULT '',
  pay_by     timestamptz
);
CREATE INDEX ON through.loan (state);
CREATE INDEX ON through.loan (owner_id);
CREATE INDEX ON through.loan (pay_by);
