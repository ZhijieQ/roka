-- Jobs given to workers with tools: what is asked of whoever does it (forms.rs).
CREATE TABLE through.worker (id uuid PRIMARY KEY, branch uuid NOT NULL, name text NOT NULL, away boolean NOT NULL DEFAULT false);
CREATE TABLE through.tool (id uuid PRIMARY KEY, branch uuid NOT NULL, name text NOT NULL);
CREATE TABLE through.job (
  id      uuid PRIMARY KEY,
  branch  uuid NOT NULL,
  title   text NOT NULL,
  closed  boolean NOT NULL DEFAULT false,
  hours   integer NOT NULL,
  -- How many hours whoever plans it lets it have at most.
  ceiling integer,
  worker  uuid REFERENCES through.worker,
  version bigint NOT NULL DEFAULT 1
);
CREATE INDEX job_branch ON through.job (branch, id);
CREATE INDEX job_worker ON through.job (worker);
CREATE INDEX worker_branch ON through.worker (branch, id);
CREATE INDEX tool_branch ON through.tool (branch, id);
