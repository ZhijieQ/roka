-- Who made a link: the system's code as part of what it does, or a person. The code takes back only invitations it sent
-- (roka::accounts::uninvite); those before this were sent by people or by code alike, and are taken as a person's.
ALTER TABLE roka_accounts.link ADD COLUMN given text NOT NULL DEFAULT 'person' CHECK (given IN ('system', 'person'));
