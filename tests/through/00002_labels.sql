-- A record about somebody, and its parts that speak of him (numbered.rs).
CREATE TABLE through.owned (id uuid PRIMARY KEY, account_id uuid NOT NULL, number bigint);
-- The numbering that may skip (tx.sequence_number).
CREATE SEQUENCE through.parcel_number;
CREATE TABLE through.label (
  owned_id uuid NOT NULL REFERENCES through.owned,
  text     text NOT NULL,
  code     text NOT NULL,
  note     text NOT NULL DEFAULT ''
);
CREATE INDEX label_owned ON through.label (owned_id);

-- Teams, their members, and tasks seen by whoever sees their team (along.rs).
CREATE TABLE through.team (id uuid PRIMARY KEY, name text NOT NULL);
CREATE TABLE through.member (id uuid PRIMARY KEY, team_id uuid NOT NULL REFERENCES through.team, account_id uuid NOT NULL);
CREATE INDEX member_account ON through.member (account_id);
CREATE INDEX member_team ON through.member (team_id);
CREATE TABLE through.task (
  id      uuid PRIMARY KEY,
  team_id uuid NOT NULL REFERENCES through.team,
  title   text NOT NULL,
  state   text NOT NULL
);
CREATE INDEX task_order ON through.task (title, id);
CREATE INDEX task_title ON through.task USING gin (roka.letter_pairs(title));
