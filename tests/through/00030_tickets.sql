-- What waits at a desk, and what was said of it (views.rs, glances.rs).
CREATE TABLE through.ticket (
  id        uuid PRIMARY KEY,
  owner_id  uuid NOT NULL,
  desk_id   uuid NOT NULL,
  state     text NOT NULL CHECK (state IN ('open', 'done')),
  title     text NOT NULL,
  opened_at timestamptz NOT NULL,
  due_at    timestamptz,
  cost      integer
);
CREATE INDEX ticket_owner ON through.ticket (owner_id, id);
CREATE INDEX ticket_desk ON through.ticket (desk_id, id);
CREATE INDEX ticket_state ON through.ticket (state, opened_at, id);
CREATE INDEX ticket_due ON through.ticket (due_at, id);
CREATE INDEX ticket_cost ON through.ticket (cost, id);
CREATE INDEX ticket_state_cost ON through.ticket (state, cost, id);

CREATE TABLE through.remark (
  id        uuid PRIMARY KEY,
  ticket_id uuid NOT NULL REFERENCES through.ticket,
  to_id     uuid NOT NULL,
  answered  boolean NOT NULL
);
CREATE INDEX remark_ticket ON through.remark (ticket_id);
CREATE INDEX remark_to ON through.remark (to_id);
