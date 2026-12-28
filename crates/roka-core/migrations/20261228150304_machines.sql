CREATE TABLE roka.machine (
  name       text PRIMARY KEY,
  does       jsonb NOT NULL,
  changed_at timestamptz NOT NULL,
  changed_by uuid,
  why        text NOT NULL,
  seen_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE roka.machine_run (
  run        uuid PRIMARY KEY,
  name       text NOT NULL,
  version    text NOT NULL,
  started_at timestamptz NOT NULL DEFAULT now(),
  seen_at    timestamptz NOT NULL DEFAULT now(),
  ended_at   timestamptz,
  report     jsonb NOT NULL
);

CREATE TABLE roka.beside (
  name       text PRIMARY KEY,
  how        jsonb,
  by_hand    boolean,
  pressed    bigint NOT NULL DEFAULT 0,
  changed_at timestamptz NOT NULL,
  changed_by uuid,
  why        text NOT NULL
);
