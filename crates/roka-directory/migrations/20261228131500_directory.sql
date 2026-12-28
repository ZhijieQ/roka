CREATE SCHEMA roka_directory;

CREATE TABLE roka_directory.person (
  id         uuid PRIMARY KEY,
  username   text NOT NULL,
  external   text,
  said       jsonb NOT NULL,
  created_at timestamptz NOT NULL,
  changed_at timestamptz NOT NULL,
  gone_at    timestamptz
);
CREATE UNIQUE INDEX person_username ON roka_directory.person (username) WHERE gone_at IS NULL;
CREATE INDEX person_external ON roka_directory.person (external) WHERE gone_at IS NULL;

CREATE TABLE roka_directory.team (
  id         uuid PRIMARY KEY,
  name       text NOT NULL UNIQUE,
  external   text,
  said       jsonb NOT NULL,
  created_at timestamptz NOT NULL,
  changed_at timestamptz NOT NULL
);
CREATE INDEX team_external ON roka_directory.team (external);

CREATE TABLE roka_directory.member (
  team_id   uuid NOT NULL REFERENCES roka_directory.team ON DELETE CASCADE,
  member_id uuid NOT NULL,
  PRIMARY KEY (team_id, member_id)
);
CREATE INDEX member_of ON roka_directory.member (member_id);
