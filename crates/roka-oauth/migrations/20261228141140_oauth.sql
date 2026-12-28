CREATE SCHEMA roka_oauth;

-- A program somebody lets in: that of an AI assistant, which said itself what it is (dynamic client registration), or another system
-- people sign in to by their account here, which an administrator put down.
CREATE TABLE roka_oauth.client (
  id            uuid PRIMARY KEY,
  kind          text NOT NULL CHECK (kind IN ('assistant', 'system')),
  name          text NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
  redirect_uris text[] NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 20),
  created_at    timestamptz NOT NULL,
  let_in_at     timestamptz, -- when somebody last let it in: an assistant that nobody does is let go of, for anybody may say he is one
  -- All below is of systems alone.
  created_by        uuid,
  on_since          timestamptz, -- none: it is off, and nobody signs in to it
  picture           text,        -- `data:image/png;base64,…`
  after_logout_uris text[] NOT NULL DEFAULT '{}',
  logout_uri        text,        -- where it is told that somebody is signed out
  public            boolean NOT NULL DEFAULT true,  -- it can keep no secret
  asks              boolean NOT NULL DEFAULT false, -- people are asked once whether it may know them
  tells_groups  boolean NOT NULL DEFAULT false,
  tells_roles       boolean NOT NULL DEFAULT false,
  everybody         boolean NOT NULL DEFAULT false, -- else: who is in one of these, holds one of these, or is one of these
  group_ids    uuid[] NOT NULL DEFAULT '{}',
  roles             text[] NOT NULL DEFAULT '{}',
  account_ids       uuid[] NOT NULL DEFAULT '{}',
  CHECK (kind = 'system' OR (public AND on_since IS NULL AND NOT everybody))
);
CREATE INDEX client_system ON roka_oauth.client (created_at) WHERE kind = 'system';

-- What a system shows that it is it: two at most, the older until it ends.
CREATE TABLE roka_oauth.secret (
  id        uuid PRIMARY KEY,
  client_id uuid NOT NULL REFERENCES roka_oauth.client ON DELETE CASCADE,
  digest    bytea NOT NULL UNIQUE, -- SHA-256
  made_at   timestamptz NOT NULL,
  until     timestamptz -- none: until there is another
);
CREATE INDEX secret_client ON roka_oauth.secret (client_id);

-- What somebody said yes to, or was sent on with, until the program takes it: good once, for a minute.
CREATE TABLE roka_oauth.code (
  digest       bytea PRIMARY KEY,
  client_id    uuid NOT NULL REFERENCES roka_oauth.client ON DELETE CASCADE,
  account_id   uuid NOT NULL,
  redirect_uri text NOT NULL,
  challenge    text NOT NULL, -- PKCE, S256
  tools        text[] NOT NULL DEFAULT '{}', -- of an assistant
  scopes       text[] NOT NULL DEFAULT '{}', -- of a system
  nonce        text,
  signed_in_at timestamptz NOT NULL,
  until        timestamptz NOT NULL,
  -- In which session he said yes: where that is over before the program takes the code (his password was changed, he was shut out),
  -- it is good for nothing.
  said_in      bytea NOT NULL,
  session_id   uuid -- what it was taken for: shown again, that ends too
);
CREATE INDEX code_client ON roka_oauth.code (client_id);

-- To which systems somebody signed in, and what he said yes to that they may know.
CREATE TABLE roka_oauth.signed_in (
  account_id uuid NOT NULL,
  client_id  uuid NOT NULL REFERENCES roka_oauth.client ON DELETE CASCADE,
  tells      text[] NOT NULL, -- what it was told, or may be
  agreed     text[] NOT NULL DEFAULT '{}',
  first_at   timestamptz NOT NULL,
  last_at    timestamptz NOT NULL,
  PRIMARY KEY (account_id, client_id)
);
CREATE INDEX signed_in_client ON roka_oauth.signed_in (client_id);

-- What the tokens are signed by that say who somebody is. A key is shown before it signs, and after.
CREATE TABLE roka_oauth.key (
  id          uuid PRIMARY KEY,
  name        text NOT NULL UNIQUE, -- `kid`
  modulus     bytea NOT NULL,
  exponent    bytea NOT NULL,
  secret      bytea, -- sealed; none once it signs no more
  signs_from  timestamptz NOT NULL,
  signs_until timestamptz CHECK (signs_until >= signs_from)
);

-- Sessions in a system that are over before their time, until that system is told.
CREATE TABLE roka_oauth.ended (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  client_id  uuid NOT NULL,
  logout_uri text NOT NULL,
  session_id uuid NOT NULL,
  account_id uuid NOT NULL,
  over_at    timestamptz NOT NULL,
  turn       bigint DEFAULT roka.outside_turn() -- what goes outside goes as it stood when this was
);

-- Whatever ends one, the row that goes says so.
CREATE FUNCTION roka_oauth.system_ended() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO roka_oauth.ended (client_id, logout_uri, session_id, account_id, over_at)
  SELECT c.id, c.logout_uri, OLD.id, OLD.account_id, OLD.refresh_until FROM roka_oauth.client c WHERE c.id = OLD.client_id AND c.logout_uri IS NOT NULL;
  RETURN NULL;
END $$;
CREATE TRIGGER system_ended AFTER DELETE ON roka_accounts.session FOR EACH ROW WHEN (OLD.kind = 'system') EXECUTE FUNCTION roka_oauth.system_ended();
-- He signed out here, and let that system stay on: it is told, and renews what it has all the same.
CREATE TRIGGER system_left AFTER UPDATE OF parent_id ON roka_accounts.session FOR EACH ROW WHEN (OLD.kind = 'system' AND OLD.parent_id IS NOT NULL AND NEW.parent_id IS NULL) EXECUTE FUNCTION roka_oauth.system_ended();
