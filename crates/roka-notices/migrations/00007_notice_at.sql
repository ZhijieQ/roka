-- A notice leaves the inbox once it is old: what is old is found by when it came.
CREATE INDEX notice_at ON roka_notices.notice (at);
