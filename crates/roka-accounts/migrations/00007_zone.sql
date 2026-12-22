-- The zone his browser last said it is in: moments are told him by it (letters, notices) where the system knows of no place he belongs to.
ALTER TABLE roka_accounts.account ADD COLUMN time_zone text CHECK (length(time_zone) <= 64);
