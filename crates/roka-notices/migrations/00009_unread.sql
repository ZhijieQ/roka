-- What somebody has not read is counted at each look.
CREATE INDEX notice_unread ON roka_notices.notice (account_id) WHERE shown AND read_at IS NULL;
