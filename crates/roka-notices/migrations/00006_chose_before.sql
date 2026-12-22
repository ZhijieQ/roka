-- Who chose where else he is told before the defaults came (00005) has chosen: what he chose stays all, the defaults are not his.
INSERT INTO roka_notices.chose (account_id) SELECT DISTINCT account_id FROM roka_notices.choice ON CONFLICT DO NOTHING;
