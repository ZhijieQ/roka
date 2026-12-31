use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use roka_core::{Context, Result};
use roka_database::{Batch, Got, Mode};

use crate::Queue;

pub(crate) const LONGER: SignedDuration = SignedDuration::from_mins(1);

const BEGINS: &str = "INSERT INTO roka_tasks.look AS l (one, now) SELECT true, CASE WHEN is_called THEN last_value ELSE last_value - 1 END FROM roka_tasks.task_number
ON CONFLICT (one) DO UPDATE SET now = excluded.now";

const LOOK: &str = "WITH was AS MATERIALIZED (
  SELECT l.*, l.next_xid <= pg_snapshot_xmin(s) OR l.next_xid >= pg_snapshot_xmax(s) AS sure
  FROM roka_tasks.look l, pg_current_snapshot() s
), news AS MATERIALIZED (
  SELECT t.name, min(t.at) FILTER (WHERE t.until IS NULL) AS first FROM was CROSS JOIN LATERAL (
    SELECT name, at, until FROM roka_tasks.task WHERE id > was.seen AND NOT stopped
    UNION ALL SELECT name, at, until FROM roka_tasks.task WHERE came > was.seen AND NOT stopped
  ) t GROUP BY t.name
), kind AS MATERIALIZED (
  SELECT name, min(first) AS first FROM (
    SELECT k.name, t.at AS first FROM was CROSS JOIN LATERAL unnest(was.names, was.firsts) AS k(name, first)
    LEFT JOIN LATERAL (SELECT at FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until IS NULL AND at >= k.first ORDER BY at, id LIMIT 1) t ON true
    UNION ALL SELECT name, first FROM news
  ) k GROUP BY name
), ended AS MATERIALIZED (
  SELECT t.id, t.until FROM was CROSS JOIN kind k CROSS JOIN LATERAL (
    SELECT id, until FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until >= was.ended AND until <= $1::timestamptz
  ) t
), again AS (
  UPDATE roka_tasks.task SET until = NULL, at = until WHERE id = ANY (ARRAY(
    SELECT id FROM roka_tasks.task WHERE id = ANY (ARRAY(SELECT id FROM ended)) AND until <= $1::timestamptz AND NOT stopped FOR UPDATE SKIP LOCKED
  )) RETURNING name, at
), written AS (
  UPDATE roka_tasks.look l SET names = k.names, firsts = k.firsts,
    seen = CASE WHEN was.sure THEN greatest(was.seen, was.next) ELSE was.seen END,
    ended = least((SELECT min(until) FROM ended), CASE WHEN was.sure THEN was.next_at ELSE was.ended END, $1::timestamptz),
    next = CASE WHEN was.sure THEN was.now ELSE was.next END,
    next_xid = CASE WHEN was.sure THEN pg_current_xact_id() ELSE was.next_xid END,
    next_at = CASE WHEN was.sure THEN $1::timestamptz ELSE was.next_at END
  FROM was, (SELECT coalesce(array_agg(name), '{}') AS names, coalesce(array_agg(first), '{}') AS firsts FROM kind) k
)
SELECT k.name, least(k.first, (SELECT min(a.at) FROM again a WHERE a.name = k.name)), (SELECT min(at) FROM again) FROM kind k";

impl Queue {
    pub(crate) async fn look(&self, cx: &Context) -> Result<HashMap<String, Option<Timestamp>>> {
        let mut ask = Batch::default();
        ask.say("SET LOCAL synchronous_commit = off");
        ask.read("tasks", BEGINS, vec![]);
        ask.read("tasks", LOOK, vec![Box::new(cx.now())]);
        let tx = roka_database::Tx::begin(&cx.write, Mode::ByIndex).await?;
        let rows = tx.commit(ask).await?.pop().map(Got::rows);
        let mut firsts = HashMap::new();
        for row in &rows.unwrap_or_default() {
            firsts.insert(row.try_get(0)?, row.try_get(1)?);
            if let Some(again) = row.try_get::<_, Option<Timestamp>>(2)? {
                cx.wake_from(again);
            }
        }
        Ok(firsts)
    }
}
