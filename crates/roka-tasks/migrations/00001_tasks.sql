CREATE SCHEMA roka_tasks;

CREATE TABLE roka_tasks.task (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name       text NOT NULL,
  key        text,            -- of one kind there is one with a key: whoever puts it in again has that one do
  input      jsonb NOT NULL,
  account_id uuid,            -- who did what it follows from
  cause      text NOT NULL,   -- the action it follows from
  run        uuid NOT NULL DEFAULT gen_random_uuid(), -- the same at every try of the same thing, another once it is begun anew
  at         timestamptz NOT NULL, -- not before; while somebody does it, until when it is his
  doing      boolean NOT NULL DEFAULT false, -- somebody does it
  again      timestamptz,     -- put in again while it was done: it is done once more, then
  tries      bigint NOT NULL DEFAULT 0,
  silent     bigint NOT NULL DEFAULT 0, -- so often taken up since a word of how it went last came back: what ends the program says none
  failed     text,            -- why, the last time
  refusal    jsonb,           -- where it was refused: the code, and what is missing
  away       text,            -- the other system that could not be reached, where that is why
  since      timestamptz,     -- since when it has not gone well
  done       bigint,          -- so many parts of so many, for something long
  parts      bigint,
  so_far     jsonb,           -- what the next part goes on from
  asked      text[] NOT NULL DEFAULT '{}', -- other systems asked, since that part, for what they would do twice: not again by itself
  stopped    boolean NOT NULL DEFAULT false, -- it waits for a person to look at it
  batch      uuid,            -- what it is a part of
  follows    uuid             -- the batch it is done after
);
-- What each kind has due is found by itself: one with a hundred thousand waiting does not stand before the others.
CREATE INDEX task_due ON roka_tasks.task (name, at, id) WHERE NOT stopped;
-- How many of a kind are being done, for one that may be so many at once: not looked for among all that is put in for later.
CREATE INDEX task_doing ON roka_tasks.task (name, at) WHERE doing AND NOT stopped;
CREATE INDEX task_stopped ON roka_tasks.task (id) WHERE stopped;
CREATE INDEX task_failing ON roka_tasks.task (since, id) WHERE failed IS NOT NULL AND NOT stopped;
CREATE UNIQUE INDEX task_key ON roka_tasks.task (name, key) WHERE key IS NOT NULL;
CREATE INDEX task_batch ON roka_tasks.task (batch, stopped) WHERE batch IS NOT NULL;

-- Work put in together. How much of it is done is what is no more there: nothing is counted up in one row that all would wait for.
CREATE TABLE roka_tasks.batch (
  id           uuid PRIMARY KEY,
  name         text NOT NULL,   -- what it is, as whoever put it in called it
  account_id   uuid,            -- who put it in
  at           timestamptz NOT NULL,
  total        bigint NOT NULL,
  dropped      bigint NOT NULL DEFAULT 0, -- not done, and not to be done any more
  then_name    text,            -- what is done once nothing of it is left to be done by itself
  then_input   jsonb,
  ended        timestamptz,     -- since when nothing is
  cancelled_at timestamptz,
  cancelled_by uuid,
  gives_kind   text,            -- the record that came of it
  gives_id     uuid
);
CREATE INDEX batch_account ON roka_tasks.batch (account_id, at);
CREATE INDEX batch_ended ON roka_tasks.batch (ended);

-- What holds for a kind of work over all instances. One that has no limit and that nobody has wait has no row.
CREATE TABLE roka_tasks.kind (
  name       text PRIMARY KEY,
  last       timestamptz, -- when one was last taken up, of a kind with a limit
  next       timestamptz, -- when the next may begin, of a kind that may so often in a while
  paused_at  timestamptz, -- since when a person has it wait
  paused_by  uuid,
  paused_why text
);

-- What is to happen to a record once a time is over. Changed only by who has the record locked.
CREATE TABLE roka_tasks.deadline (
  record_id  uuid NOT NULL,
  name       text NOT NULL,
  kind       text NOT NULL,        -- that of the record
  counts     text NOT NULL,        -- what it is counted in: 'time', 'working_time', 'working_days'
  amount     bigint NOT NULL,      -- so many milliseconds, or days, from `since` on
  since      timestamptz NOT NULL,
  place_kind text,                 -- by whose calendar
  place_id   uuid,
  at         timestamptz,          -- the moment it is reached; none while it stands still
  remains    bigint,               -- so many milliseconds, or working days, remain while it does
  clock      time,                 -- of one in working days that stood still: until which time of the last of them
  over       uuid[] NOT NULL DEFAULT '{}', -- other records it changes: nobody changes them before it either
  cause      text NOT NULL,        -- the action that set it
  gave_up    boolean NOT NULL DEFAULT false, -- what is to happen came to nothing: a person looks at it, and nobody waits for it
  PRIMARY KEY (record_id, name),
  CHECK ((at IS NULL) <> (remains IS NULL)),
  CHECK ((place_kind IS NULL) = (place_id IS NULL))
);
-- What is due of a kind, asked wherever records of it are looked for by a rule.
CREATE INDEX deadline_due ON roka_tasks.deadline (name, at) WHERE NOT gave_up;
CREATE INDEX deadline_over ON roka_tasks.deadline USING gin (over) WHERE over <> '{}';
