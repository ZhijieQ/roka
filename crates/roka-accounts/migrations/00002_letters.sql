-- The language somebody chose for what the program says to him: letters, notices. None: the one his request asks for, else the
-- deployment's.
ALTER TABLE roka_accounts.account ADD COLUMN language text CHECK (language ~ '^[A-Za-z0-9]{1,8}(-[A-Za-z0-9]{1,8}){0,4}$');

-- Mail to this address comes back for good: none goes there, until he has another.
ALTER TABLE roka_accounts.login ADD COLUMN bounced_at timestamptz;
