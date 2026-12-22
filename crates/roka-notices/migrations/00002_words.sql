-- What a notice says is put in the words of whoever reads it when he reads it: a key with what goes in, or words as they are.
ALTER TABLE roka_notices.notice ADD COLUMN said jsonb;
UPDATE roka_notices.notice SET said = jsonb_build_object('plain', text);
ALTER TABLE roka_notices.notice ALTER COLUMN said SET NOT NULL, DROP COLUMN text;
