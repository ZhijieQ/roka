CREATE TABLE through.room (
  id       uuid PRIMARY KEY,
  released bigint NOT NULL DEFAULT 0
);
CREATE TABLE through.offer (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL,
  room_id    uuid NOT NULL REFERENCES through.room,
  state      text NOT NULL,
  nudged     bigint NOT NULL DEFAULT 0,
  goes_wrong text
);
