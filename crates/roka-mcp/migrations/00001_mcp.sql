CREATE SCHEMA roka_mcp;

-- An AI assistant's program, as it said itself what it is (dynamic client registration): who lets it in sees its name.
CREATE TABLE roka_mcp.client (
  id            uuid PRIMARY KEY,
  name          text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
  redirect_uris text[] NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 10),
  created_at    timestamptz NOT NULL,
  let_in_at     timestamptz -- when somebody last let it in: one that nobody does is let go of, for anybody may say he is one
);

-- What somebody said yes to, until the assistant takes it: good once, for a minute.
CREATE TABLE roka_mcp.code (
  digest       bytea PRIMARY KEY,
  client_id    uuid NOT NULL REFERENCES roka_mcp.client ON DELETE CASCADE,
  account_id   uuid NOT NULL,
  redirect_uri text NOT NULL,
  challenge    text NOT NULL, -- PKCE, S256
  tools        text[] NOT NULL,
  until        timestamptz NOT NULL,
  -- In which session he said yes: where that is over before the assistant takes the code (his password was changed, he was shut out),
  -- it is good for nothing.
  said_in      bytea NOT NULL,
  session_id   uuid -- what it was taken for: shown again, that ends too
);

-- What an assistant would change, until the person says yes or no in our pages: ten minutes.
CREATE TABLE roka_mcp.waiting (
  id         uuid PRIMARY KEY,
  session_id uuid NOT NULL, -- the assistant's
  account_id uuid NOT NULL,
  tool       text NOT NULL,
  asked      jsonb NOT NULL,
  made_at    timestamptz NOT NULL,
  until      timestamptz NOT NULL,
  state      text NOT NULL CHECK (state IN ('waiting', 'running', 'done', 'refused', 'failed')), -- running: begun, how it ended unknown
  status     integer,
  answer     jsonb
);
CREATE INDEX waiting_account ON roka_mcp.waiting (account_id, id);
CREATE INDEX waiting_made ON roka_mcp.waiting (made_at);
