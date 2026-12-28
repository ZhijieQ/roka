ALTER TABLE roka.audit ADD COLUMN mark bytea, ADD COLUMN prints bytea, ADD COLUMN salt_whence bytea, ADD COLUMN salt_changes bytea;

CREATE TABLE roka.audit_key (
  id     uuid PRIMARY KEY,
  nth    integer NOT NULL UNIQUE,
  under  text NOT NULL,
  sealed bytea NOT NULL,
  at     timestamptz NOT NULL
);

CREATE TABLE roka.audit_proved (
  what   text NOT NULL,
  since  timestamptz NOT NULL,
  until  timestamptz,
  signed bytea NOT NULL,
  PRIMARY KEY (what, since)
);

CREATE TABLE roka.audit_waits (
  id   uuid PRIMARY KEY,
  mark bytea NOT NULL
);

CREATE TABLE roka.audit_section (
  n       bigint PRIMARY KEY,
  chain   uuid NOT NULL,
  at      timestamptz NOT NULL,
  rows    integer NOT NULL,
  before  bytea NOT NULL,
  body    bytea NOT NULL,
  digest  bytea NOT NULL,
  signed  bytea NOT NULL,
  sent_at timestamptz,
  refused boolean NOT NULL DEFAULT false
);
ALTER TABLE roka.audit_section ALTER COLUMN body SET STORAGE EXTERNAL;
CREATE INDEX audit_section_unsent ON roka.audit_section (n) WHERE sent_at IS NULL AND NOT refused;

CREATE TABLE roka.audit_checked (
  one       boolean PRIMARY KEY DEFAULT true CHECK (one),
  upto      bigint NOT NULL DEFAULT 0,
  aim       bigint NOT NULL DEFAULT 0,
  turn      bigint NOT NULL DEFAULT 0,
  turn_left bigint NOT NULL DEFAULT 0,
  digest    bytea,
  begun_at  timestamptz,
  ended_at  timestamptz
);

CREATE TABLE roka.audit_fault (
  id         uuid PRIMARY KEY,
  fault      text NOT NULL CHECK (fault IN ('gone', 'altered', 'added', 'section_gone', 'section_altered', 'choice')),
  n          bigint NOT NULL,
  entry      uuid,
  at         timestamptz,
  action     text,
  kind       text,
  record_id  uuid,
  account_id uuid,
  acting_id  uuid,
  found_at   timestamptz NOT NULL,
  seen_at    timestamptz,
  seen_by    uuid,
  seen_why   text,
  UNIQUE NULLS NOT DISTINCT (fault, n, entry)
);

CREATE OR REPLACE FUNCTION roka.forget_in_audit(p_account uuid, p_at timestamptz, p_after uuid, p_most integer, OUT cleared bigint, OUT last uuid)
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  own   uuid[];
  other bigint;
BEGIN
  PERFORM set_config('roka.removing', 'yes', true), set_config('roka.old', 'forgets', true);
  own := ARRAY(SELECT id FROM roka.audit WHERE account_id = p_account AND id > p_after ORDER BY id LIMIT p_most);
  UPDATE roka.audit SET address = NULL, agent = '', detail = NULL, salt_whence = NULL WHERE id = ANY (own);
  WITH these AS (SELECT id FROM roka.audit WHERE personal_of = p_account LIMIT p_most)
  UPDATE roka.audit a SET changes = changes - personal, personal = NULL, personal_of = NULL, salt_changes = NULL FROM these WHERE a.id = these.id;
  GET DIAGNOSTICS other = ROW_COUNT;
  PERFORM set_config('roka.removing', '', true), set_config('roka.old', '', true);
  cleared := cardinality(own) + other;
  IF cardinality(own) >= p_most OR other >= p_most THEN
    last := coalesce(own[cardinality(own)], p_after);
  END IF;
  IF cleared > 0 OR p_after = '00000000-0000-0000-0000-000000000000' THEN
    INSERT INTO roka.removal (at, what, account_id, rows) VALUES (p_at, 'account', p_account, cleared);
  END IF;
END $$;
