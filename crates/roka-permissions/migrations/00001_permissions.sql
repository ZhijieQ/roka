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

-- What was in a role, and since when: for who asks what somebody could do on some day.
CREATE TABLE roka_permissions.role_was (
  name        text NOT NULL REFERENCES roka_permissions.role,
  since       timestamptz NOT NULL,
  everything  boolean NOT NULL,
  permissions text[] NOT NULL,
  disabled    boolean NOT NULL,
  PRIMARY KEY (name, since)
);

-- Who holds which role over what, from when and until when. One that is taken back, or that another took the place of, stays with the
-- moment it ended: its id says the same for as long as the audit names it.
CREATE TABLE roka_permissions.grant (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  role       text NOT NULL REFERENCES roka_permissions.role,
  scope      text NOT NULL CHECK (scope IN ('everything', 'own', 'place')),
  place_kind text,
  place_id   uuid,
  below      boolean NOT NULL DEFAULT true, -- in the place and all within it; else in the place alone
  begins_at  timestamptz, -- none: from when it was given
  until      timestamptz,
  given_by   uuid,
  given_at   timestamptz NOT NULL,
  ended_at   timestamptz,
  ended_by   uuid,
  CHECK ((scope = 'place') = (place_kind IS NOT NULL AND place_id IS NOT NULL)),
  CHECK (scope = 'place' OR below),
  CHECK (until > begins_at)
);
-- One of a role in one scope at a time.
CREATE UNIQUE INDEX grant_one ON roka_permissions.grant (account_id, role, scope, place_kind, place_id) NULLS NOT DISTINCT WHERE ended_at IS NULL;
-- What is over grows for years: who asks what is held now never meets it, and who asks for some day only what ended after that.
CREATE INDEX grant_was ON roka_permissions.grant (account_id, ended_at) WHERE ended_at IS NOT NULL;
CREATE INDEX grant_place ON roka_permissions.grant (place_kind, place_id) WHERE scope = 'place';
CREATE INDEX grant_role ON roka_permissions.grant (role) WHERE ended_at IS NULL;
CREATE INDEX grant_everywhere ON roka_permissions.grant (role) WHERE scope = 'everything' AND ended_at IS NULL;
CREATE INDEX grant_ended ON roka_permissions.grant (ended_at) WHERE ended_at IS NOT NULL;

-- For a time something he holds does not count, and then does again: one role in one scope, whichever grant gives it, or all of it
-- (role is null). There may be several at once, each for its own reason: it counts when none is left.
CREATE TABLE roka_permissions.pause (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL REFERENCES roka_accounts.account,
  role       text REFERENCES roka_permissions.role,
  scope      text,
  place_kind text,
  place_id   uuid,
  why        text NOT NULL,
  begun_at   timestamptz NOT NULL,
  begun_by   uuid, -- none: the system
  until      timestamptz CHECK (until > begun_at), -- it ends then by itself
  ended_at   timestamptz,
  ended_by   uuid,
  CHECK ((role IS NULL) = (scope IS NULL)),
  CHECK (place_kind IS NULL OR role IS NOT NULL)
);
CREATE INDEX pause_account ON roka_permissions.pause (account_id) WHERE ended_at IS NULL;
CREATE INDEX pause_was ON roka_permissions.pause (account_id, ended_at) WHERE ended_at IS NOT NULL;
CREATE INDEX pause_ended ON roka_permissions.pause (ended_at) WHERE ended_at IS NOT NULL;

-- For a time somebody does for another what that one may by these of his roles. What the other holds is not copied.
CREATE TABLE roka_permissions.stand_in (
  id        uuid PRIMARY KEY,
  for_id    uuid NOT NULL REFERENCES roka_accounts.account,
  by_id     uuid NOT NULL REFERENCES roka_accounts.account CHECK (by_id <> for_id),
  roles     text[] NOT NULL CHECK (cardinality(roles) > 0),
  begins_at timestamptz NOT NULL,
  until     timestamptz NOT NULL CHECK (until > begins_at),
  given_by  uuid, -- none: the system
  given_at  timestamptz NOT NULL,
  ended_at  timestamptz -- before its time
);
CREATE INDEX stand_in_by ON roka_permissions.stand_in (by_id);
CREATE INDEX stand_in_for ON roka_permissions.stand_in (for_id);
CREATE INDEX stand_in_until ON roka_permissions.stand_in (until);

-- What is held now: by whom, and as whom where he only stands in for that one. Every question of who holds what goes by this, and
-- the database reads it as a part of what asks. What is over or paused is so whatever the clock of who asks says: only what begins
-- or ends by the clock is weighed by it.
CREATE FUNCTION roka_permissions.held(p_now timestamptz)
RETURNS TABLE (grant_id uuid, account_id uuid, as_id uuid, role text, scope text, place_kind text, place_id uuid, below boolean, until timestamptz, given_by uuid)
LANGUAGE sql STABLE AS $$
  SELECT g.id, g.account_id, NULL::uuid, g.role, g.scope, g.place_kind, g.place_id, g.below, g.until, g.given_by
  FROM roka_permissions.grant g
  WHERE g.ended_at IS NULL AND (g.begins_at IS NULL OR g.begins_at <= p_now) AND (g.until IS NULL OR g.until > p_now)
    AND NOT EXISTS (
      SELECT FROM roka_permissions.pause p WHERE p.account_id = g.account_id AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > p_now)
      AND (p.role IS NULL OR (p.role, p.scope) = (g.role, g.scope) AND (p.place_kind, p.place_id) IS NOT DISTINCT FROM (g.place_kind, g.place_id)))
  UNION ALL
  SELECT g.id, s.by_id, s.for_id, g.role, g.scope, g.place_kind, g.place_id, g.below, least(g.until, s.until), g.given_by
  FROM roka_permissions.stand_in s
  JOIN roka_accounts.account a ON a.id = s.for_id AND a.state = 'active'
  JOIN roka_permissions.grant g ON g.account_id = s.for_id AND g.role = ANY (s.roles)
  WHERE s.ended_at IS NULL AND s.begins_at <= p_now AND s.until > p_now
    AND g.ended_at IS NULL AND (g.begins_at IS NULL OR g.begins_at <= p_now) AND (g.until IS NULL OR g.until > p_now)
    AND NOT EXISTS (
      SELECT FROM roka_permissions.pause p WHERE p.account_id IN (s.for_id, s.by_id) AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > p_now)
      AND (p.role IS NULL OR p.account_id = s.for_id AND (p.role, p.scope) = (g.role, g.scope) AND (p.place_kind, p.place_id) IS NOT DISTINCT FROM (g.place_kind, g.place_id)))
$$;

-- That somebody holds something over this: everything, his own (at: himself), or a place of a kind (`place:store`, at: which).
CREATE TYPE roka_permissions.holding AS (account_id uuid, over text, at uuid);

-- What one held at a moment that has passed, with what was in each role then.
CREATE FUNCTION roka_permissions.held_then(p_account uuid, p_at timestamptz)
RETURNS TABLE (grant_id uuid, as_id uuid, role text, scope text, place_kind text, place_id uuid, below boolean, everything boolean, permissions text[])
LANGUAGE sql STABLE AS $$
  SELECT g.id, whose.as_id, g.role, g.scope, g.place_kind, g.place_id, g.below, r.everything, r.permissions
  FROM (
    SELECT p_account AS account_id, NULL::uuid AS as_id, NULL::text[] AS roles
    UNION ALL
    SELECT s.for_id, s.for_id, s.roles FROM roka_permissions.stand_in s
    WHERE s.by_id = p_account AND s.given_at <= p_at AND s.begins_at <= p_at AND s.until > p_at AND (s.ended_at IS NULL OR s.ended_at > p_at)
  ) whose
  JOIN LATERAL (
    SELECT * FROM roka_permissions.grant o WHERE o.account_id = whose.account_id AND o.ended_at IS NULL
    UNION ALL
    SELECT * FROM roka_permissions.grant o WHERE o.account_id = whose.account_id AND o.ended_at > p_at
  ) g ON whose.roles IS NULL OR g.role = ANY (whose.roles)
  JOIN LATERAL (
    SELECT w.everything, w.permissions, w.disabled FROM roka_permissions.role_was w WHERE w.name = g.role AND w.since <= p_at ORDER BY w.since DESC LIMIT 1
  ) r ON NOT r.disabled
  WHERE g.given_at <= p_at AND (g.begins_at IS NULL OR g.begins_at <= p_at) AND (g.until IS NULL OR g.until > p_at)
    AND NOT EXISTS (
      SELECT FROM (
        SELECT * FROM roka_permissions.pause o WHERE o.account_id IN (g.account_id, p_account) AND o.ended_at IS NULL
        UNION ALL
        SELECT * FROM roka_permissions.pause o WHERE o.account_id IN (g.account_id, p_account) AND o.ended_at > p_at
      ) p
      WHERE p.begun_at <= p_at AND (p.until IS NULL OR p.until > p_at)
      AND (p.role IS NULL OR p.account_id = g.account_id AND (p.role, p.scope) = (g.role, g.scope) AND (p.place_kind, p.place_id) IS NOT DISTINCT FROM (g.place_kind, g.place_id)))
    AND NOT EXISTS (
      SELECT FROM roka_accounts.shut o WHERE o.account_id IN (g.account_id, p_account) AND o.begun_at <= p_at AND (o.ended_at IS NULL OR o.ended_at > p_at))
$$;

-- Goes up when a role has changed: each instance keeps the roles in memory and sees by it whether they are still so.
CREATE TABLE roka_permissions.version (n bigint NOT NULL);
INSERT INTO roka_permissions.version VALUES (1);
CREATE UNIQUE INDEX version_one ON roka_permissions.version ((true));
