-- The days the firm has filled in: off on a weekday, or working on a weekend. Every other day is as the week has it: Monday to
-- Friday working.
CREATE TABLE roka.work_day (
  day        date PRIMARY KEY,
  working    boolean NOT NULL,
  changed_by uuid,
  changed_at timestamptz NOT NULL
);
