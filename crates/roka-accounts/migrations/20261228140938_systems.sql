-- Somebody signed in to another system by his account here: `digest` is of the token that system may ask by who he is (until), `refresh`
-- of the one it renews that by, where he let it stay on; after refresh_until it is forgotten, renewed or not.
ALTER TABLE roka_accounts.session
  ADD COLUMN parent_id     uuid,        -- the session he said it in, as long as that has not been ended
  ADD COLUMN scopes        text[],      -- what the system may be told
  ADD COLUMN asks_for      text[],      -- which of them the token of now is for
  ADD COLUMN signed_in_at  timestamptz, -- when he had last shown that it is he
  DROP CONSTRAINT session_kind_check,
  DROP CONSTRAINT session_until,
  DROP CONSTRAINT session_assistant,
  ADD CONSTRAINT session_kind_check CHECK (kind IN ('browser', 'device', 'program', 'own', 'assistant', 'system')) NOT VALID,
  ADD CONSTRAINT session_until CHECK ((kind IN ('program', 'own', 'assistant', 'system')) = (until IS NOT NULL)) NOT VALID,
  ADD CONSTRAINT session_assistant CHECK (kind = 'system' OR (kind = 'assistant') = (tools IS NOT NULL AND client_id IS NOT NULL AND refresh IS NOT NULL AND refresh_until IS NOT NULL)) NOT VALID,
  ADD CONSTRAINT session_system CHECK ((kind = 'system') = (scopes IS NOT NULL AND asks_for IS NOT NULL AND signed_in_at IS NOT NULL) AND (kind <> 'system' OR (client_id IS NOT NULL AND refresh_until IS NOT NULL AND tools IS NULL)) AND (parent_id IS NULL OR kind = 'system')) NOT VALID;
