CREATE SCHEMA roka_permissions;

-- A set of permissions. Those the program comes with are brought up to date with it until somebody has changed them.
CREATE TABLE roka_permissions.role (
  name        text PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9_]{0,62}$'),
  title       text NOT NULL,
  everything  boolean NOT NULL DEFAULT false, -- all permissions there are and will be: of the administrator alone
  permissions text[] NOT NULL,
  offered     text[] NOT NULL DEFAULT '{}', -- what the program had in it when somebody last looked at it
  edited      boolean NOT NULL DEFAULT false,
  disabled_at timestamptz
);

-- Who holds which role over what, and until when.
CREATE TABLE roka_permissions.grant (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  role       text NOT NULL REFERENCES roka_permissions.role,
  scope      text NOT NULL CHECK (scope IN ('everything', 'own', 'place')),
  place_kind text,
  place_id   uuid,
  below      boolean NOT NULL DEFAULT true, -- in the place and all within it; else in the place alone
  until      timestamptz,
  given_by   uuid,
  given_at   timestamptz NOT NULL,
  CHECK ((scope = 'place') = (place_kind IS NOT NULL AND place_id IS NOT NULL)),
  CHECK (scope = 'place' OR below),
  UNIQUE NULLS NOT DISTINCT (account_id, role, scope, place_kind, place_id)
);
CREATE INDEX grant_place ON roka_permissions.grant (place_kind, place_id) WHERE scope = 'place';
CREATE INDEX grant_role ON roka_permissions.grant (role);

-- Goes up when a role has changed: each instance keeps the roles in memory and sees by it whether they are still so.
CREATE TABLE roka_permissions.version (n bigint NOT NULL);
INSERT INTO roka_permissions.version VALUES (1);
CREATE UNIQUE INDEX version_one ON roka_permissions.version ((true));
