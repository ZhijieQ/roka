-- For a migration of a system: who did a step of a record before anybody wrote it down (`Resource::apart`, `Operation::signed`), from its
-- own fields. `p_at` none: nobody knows when; it keeps two steps apart as ever, and is not told.
CREATE FUNCTION roka.step_was_done(p_kind text, p_record uuid, p_step text, p_account uuid, p_at timestamptz DEFAULT NULL) RETURNS void
LANGUAGE sql AS $$
  INSERT INTO roka.step (kind, record_id, step, account_id, at)
  SELECT p_kind, p_record, p_step, p_account, p_at WHERE p_account IS NOT NULL ON CONFLICT DO NOTHING
$$;

-- The same from the audit, as far as that goes back, for all records of a kind: who did `p_action` the last time did `p_step`, and whoever
-- he stood in for. How many it wrote down.
CREATE FUNCTION roka.steps_from_audit(p_kind text, p_action text, p_step text) RETURNS bigint
LANGUAGE sql AS $$
  WITH last AS (
    SELECT DISTINCT ON (a.record_id) a.record_id, a.account_id, a.acting_id, a.at FROM roka.audit a
    WHERE a.kind = p_kind AND a.action = p_action AND a.outcome = 'done' AND a.account_id IS NOT NULL AND a.op IS DISTINCT FROM 'delete'
    ORDER BY a.record_id, a.at DESC, a.id DESC),
  written AS (
    INSERT INTO roka.step (kind, record_id, step, account_id, acting_id, at)
    SELECT p_kind, l.record_id, p_step, l.account_id, l.acting_id, l.at FROM last l
    UNION ALL SELECT p_kind, l.record_id, p_step, l.acting_id, l.acting_id, l.at FROM last l WHERE l.acting_id <> l.account_id
    ON CONFLICT DO NOTHING RETURNING 1)
  SELECT count(*) FROM written
$$;

-- For a migration of a system that calls an operation another name: what was done by the old one keeps two steps apart by the new one.
CREATE FUNCTION roka.rename_step(p_kind text, p_from text, p_to text) RETURNS bigint
LANGUAGE sql AS $$
  WITH was AS (DELETE FROM roka.step s WHERE s.kind = p_kind AND s.step = p_from RETURNING s.*),
  written AS (
    INSERT INTO roka.step (kind, record_id, step, account_id, acting_id, at)
    SELECT w.kind, w.record_id, p_to, w.account_id, w.acting_id, w.at FROM was w ON CONFLICT DO NOTHING RETURNING 1)
  SELECT count(*) FROM written
$$;
