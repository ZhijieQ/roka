-- Whoever is let in at a few addresses only: he signs in by a password as a person does, and is none anywhere else.
ALTER TABLE roka_accounts.account
  DROP CONSTRAINT account_kind_check,
  DROP CONSTRAINT account_check,
  ADD CONSTRAINT account_kind_check CHECK (kind IN ('person', 'guest', 'program')),
  ADD CONSTRAINT account_check CHECK (kind <> 'program' OR password IS NULL);

-- A guest and a person who are one: whoever came in as the person may go on as the guest. One of each at most, and he who signs in
-- as the person tied them, for that is the one that opens more.
CREATE TABLE roka_accounts.pair (
  guest_id  uuid PRIMARY KEY REFERENCES roka_accounts.account,
  person_id uuid NOT NULL UNIQUE REFERENCES roka_accounts.account,
  since     timestamptz NOT NULL
);

-- The session of a person who goes on as the guest he is paired with. Whose it is stays: it is ended with his, and he is himself
-- again as soon as there is no such guest.
ALTER TABLE roka_accounts.session
  ADD COLUMN as_guest boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT session_as_guest CHECK (NOT as_guest OR (kind IN ('browser', 'device') AND looks_as IS NULL));
