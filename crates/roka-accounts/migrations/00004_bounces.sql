-- How often mail to the address came back for good since it last went through: once may be the other side's mistake.
ALTER TABLE roka_accounts.login ADD COLUMN bounces integer NOT NULL DEFAULT 0;
