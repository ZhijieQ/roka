-- Hours of each day, where he is, in which nothing but the inbox tells him anything.
CREATE TABLE roka_notices.quiet (
  account_id uuid PRIMARY KEY REFERENCES roka_accounts.account,
  starts     time NOT NULL,
  ends       time NOT NULL, -- earlier than starts: over midnight
  zone       text NOT NULL,
  CHECK (starts <> ends)
);

-- Whose notice of what sort went on a way out, to tell how long ago the last of a sort went. Held: it waits for the end of ten
-- minutes after the last, and goes with the others then (gathered).
ALTER TABLE roka_notices.sent ADD COLUMN account_id uuid, ADD COLUMN kind text;
UPDATE roka_notices.sent s SET account_id = n.account_id, kind = n.kind FROM roka_notices.notice n WHERE n.id = s.notice_id;
DELETE FROM roka_notices.sent WHERE account_id IS NULL OR outcome <> 'sent';
ALTER TABLE roka_notices.sent ALTER COLUMN account_id SET NOT NULL, ALTER COLUMN kind SET NOT NULL,
  DROP CONSTRAINT sent_outcome_check,
  ADD CONSTRAINT sent_outcome_check CHECK (outcome IN ('sent', 'held', 'gathered'));
CREATE INDEX sent_lately ON roka_notices.sent (account_id, kind, channel, at);
CREATE INDEX sent_at ON roka_notices.sent (at);
