CREATE TABLE roka.outside (
  name       text PRIMARY KEY,
  simulated  boolean NOT NULL,
  turn       bigint NOT NULL DEFAULT 0,
  stamp      text,
  answers    text NOT NULL DEFAULT 'usual' CHECK (answers IN ('usual', 'refuses', 'slow', 'silent', 'twice')),
  changed_by uuid,
  changed_at timestamptz
);
CREATE FUNCTION roka.outside_turn() RETURNS bigint LANGUAGE sql STABLE AS $$ SELECT coalesce(max(turn), 0) FROM roka.outside $$;

CREATE TABLE roka.outside_sent (
  id       uuid PRIMARY KEY,
  name     text NOT NULL,
  at       timestamptz NOT NULL,
  goes_to  text NOT NULL,
  said     jsonb NOT NULL,
  answers  text NOT NULL
);
CREATE INDEX outside_sent_of ON roka.outside_sent (name, id DESC);
CREATE INDEX outside_sent_at ON roka.outside_sent (at);
ALTER TABLE roka.audit ADD COLUMN turn bigint;
