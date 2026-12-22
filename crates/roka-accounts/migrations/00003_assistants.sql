-- An AI assistant somebody let in: its access token lasts ten minutes (until); the token it renews it by is used once, and
-- lasts thirty days unused (refresh_until). It only reaches the tools he gave it.
ALTER TABLE roka_accounts.session
  DROP CONSTRAINT session_kind_check,
  ADD CONSTRAINT session_kind_check CHECK (kind IN ('browser', 'device', 'program', 'assistant')),
  DROP CONSTRAINT session_check,
  DROP CONSTRAINT session_check1,
  ADD COLUMN tools text[],
  ADD COLUMN client_id uuid,
  ADD COLUMN refresh bytea UNIQUE,         -- SHA-256 of the token it renews by
  ADD COLUMN refresh_until timestamptz,
  ADD CONSTRAINT session_until CHECK ((kind IN ('program', 'assistant')) = (until IS NOT NULL)),
  ADD CONSTRAINT session_confirmed CHECK ((kind IN ('program', 'assistant')) = (confirmed_at IS NULL)),
  ADD CONSTRAINT session_assistant CHECK ((kind = 'assistant') = (tools IS NOT NULL AND client_id IS NOT NULL AND refresh IS NOT NULL AND refresh_until IS NOT NULL));
-- Every token an assistant renewed by, as long as its session lasts: one shown again means somebody else has it, and the session
-- ends.
CREATE TABLE roka_accounts.renewed (
  digest     bytea PRIMARY KEY,
  session_id uuid NOT NULL REFERENCES roka_accounts.session ON DELETE CASCADE
);
