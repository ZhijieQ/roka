-- Whose password was tried, by whichever of his logins: however many he has, it is tried only so often. None where nobody has that
-- login, and where the password was not looked at because he waits. No reference: writing one would take longer than for a login that
-- nobody has, and an account is never deleted.
ALTER TABLE roka_accounts.attempt ADD COLUMN account_id uuid;
