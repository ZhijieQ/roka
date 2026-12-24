-- Gadgets of halls and what is noted of them, for what is written wrongly (wrong.rs).
CREATE TABLE through.gadget (
  id       uuid PRIMARY KEY,
  owner_id uuid NOT NULL,
  hall_id  uuid NOT NULL REFERENCES through.hall,
  name     text NOT NULL,
  free     boolean NOT NULL
);
CREATE INDEX gadget_owner ON through.gadget (owner_id, id DESC);
CREATE INDEX gadget_hall ON through.gadget (hall_id, id DESC);
CREATE TABLE through.gadget_note (id uuid PRIMARY KEY, gadget_id uuid NOT NULL REFERENCES through.gadget, seen_by uuid, words text NOT NULL);
CREATE INDEX gadget_note_gadget ON through.gadget_note (gadget_id);
