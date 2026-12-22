CREATE SCHEMA roka_tasks;

CREATE TABLE roka_tasks.task (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name       text NOT NULL,
  input      jsonb NOT NULL,
  account_id uuid,            -- who did what it follows from
  cause      text NOT NULL,   -- the action it follows from
  at         timestamptz NOT NULL, -- not before; while somebody does it, until when it is his
  tries      bigint NOT NULL DEFAULT 0,
  failed     text,            -- why, the last time
  done       bigint,          -- so many parts of so many, for something long
  parts      bigint,
  so_far     jsonb,           -- what the next part goes on from
  stopped    boolean NOT NULL DEFAULT false -- it waits for a person to look at it
);
CREATE INDEX task_waiting ON roka_tasks.task (at, id) WHERE NOT stopped;
CREATE INDEX task_stopped ON roka_tasks.task (id) WHERE stopped;
