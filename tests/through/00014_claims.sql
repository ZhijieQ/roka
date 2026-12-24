-- What people ask to be paid back, in an office, and who approved it (tests/all/stand_in.rs).
CREATE TABLE through.claim (
  id          uuid PRIMARY KEY,
  owner_id    uuid NOT NULL,
  office_id   uuid NOT NULL,
  state       text NOT NULL,
  approved_by uuid,
  approved_as uuid, -- for whom he stood in
  approved_through uuid[] NOT NULL DEFAULT '{}',
  note        text NOT NULL DEFAULT ''
);
CREATE INDEX claim_owner ON through.claim (owner_id, id DESC);
CREATE INDEX claim_waiting ON through.claim (state, id DESC);
