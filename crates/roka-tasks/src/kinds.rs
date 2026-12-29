//! What holds for a kind of work over all instances together: how many at once, how many in a while, and that a person has it wait.

use std::time::Duration;

use jiff::Timestamp;
use roka_core::{Account, Id, Reader, Record, Refusal, Result, Tx};
use tokio_postgres::types::ToSql;

use crate::Queue;

/// So many in a while, over all instances: what another system says it takes at the most. However the while is laid, no more than
/// that begin in it; a twentieth of them may begin at the same moment, and the rest one after the other, each a little after the
/// one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub most: u32,
    pub each: Duration,
}

impl Pace {
    pub const fn a_second(most: u32) -> Self {
        Self {
            most,
            each: Duration::from_secs(1),
        }
    }
    pub const fn a_minute(most: u32) -> Self {
        Self {
            most,
            each: Duration::from_mins(1),
        }
    }
    pub const fn an_hour(most: u32) -> Self {
        Self {
            most,
            each: Duration::from_hours(1),
        }
    }

    /// How long after one the next may begin, in microseconds, and how many may at the same moment. The first of them all begin
    /// at once, the rest in what is left of the while: together never more than may.
    pub(crate) fn apart(self) -> (i64, i64) {
        let most = i64::from(self.most.max(1));
        let burst = 1 + most / 20;
        let each = i64::try_from(self.each.as_micros()).unwrap_or(i64::MAX);
        // Up, or the last would come a moment early.
        let slots = most - burst + 1;
        ((each / slots) + i64::from(each % slots > 0), burst)
    }
}

/// Of the kinds that have a limit over all instances one at a time is taken from, so that what is counted holds until it is taken: a
/// lock by the name for as long as the transaction, in one order. Only where something of it is due, from $3 on.
pub(crate) const LOCK: &str = "SELECT pg_advisory_xact_lock(k.key) FROM (
  SELECT DISTINCT hashtextextended(name, 7201) AS key FROM unnest($1::text[], $3::timestamptz[]) AS k(name, first)
  WHERE EXISTS (SELECT FROM roka_tasks.task t WHERE t.name = k.name AND NOT t.stopped AND t.until IS NULL AND t.at >= k.first AND t.at <= $2) ORDER BY 1
) k";

/// $1 to $6 are the kinds, how many of each this instance has places for, until when one taken now is its own, how many there may be
/// over all instances (none: as many as like), how many microseconds the beginnings are apart (none: they are not) and how many may
/// be at once; $7 is now; $8 and $9 are the lane of each and how many places that has; before $10 none of it is due, so that what
/// was done and is not cleared away yet is not gone through. Of each lane the first of each kind, then the second of each, so that all
/// have their turn. It waits for no disk, unless one of them may only be so many or begin so often: a taking the database forgets,
/// which only happens where it ends itself, has the task done again, as when a program ends. A look finds what is nobody's any more from
/// where the last one got to: that is moved back where the clock was.
pub(crate) const TAKE: &str = "WITH low AS (
  UPDATE roka_tasks.look SET ended = least(ended, k.until), next_at = least(next_at, k.until) FROM (SELECT min(until) AS until FROM unnest($3::timestamptz[]) AS k(until)) k WHERE greatest(ended, next_at) > k.until
), kind AS MATERIALIZED (
  SELECT k.name, k.until, k.in_all, k.apart, k.lane, k.places, k.first, s.from_then, least(k.room,
    CASE WHEN k.in_all IS NOT NULL THEN k.in_all - (SELECT count(*) FROM roka_tasks.task o WHERE o.name = k.name AND NOT o.stopped AND o.until > $7) END,
    CASE WHEN k.apart IS NOT NULL THEN floor(extract(epoch FROM $7 - s.from_then) * 1000000 / k.apart)::bigint + 1 END) AS room
  FROM unnest($1::text[], $2::bigint[], $3::timestamptz[], $4::bigint[], $5::bigint[], $6::bigint[], $8::text[], $9::bigint[], $10::timestamptz[]) AS k(name, room, until, in_all, apart, burst, lane, places, first)
  LEFT JOIN roka_tasks.kind l ON l.name = k.name
  CROSS JOIN LATERAL (SELECT greatest(l.next, $7::timestamptz - (k.burst - 1) * k.apart * interval '1 microsecond') AS from_then) s
  WHERE l.paused_at IS NULL
), due AS (
  SELECT t.id, t.at, k.until, k.lane, k.places, row_number() OVER (PARTITION BY k.name ORDER BY t.at, t.id) AS nth
  FROM kind k CROSS JOIN LATERAL (
    SELECT id, at FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until IS NULL AND at >= k.first AND at <= $7 ORDER BY at, id LIMIT greatest(k.room, 0) FOR UPDATE SKIP LOCKED
  ) t
), mine AS MATERIALIZED (
  SELECT id, until FROM (SELECT id, until, places, row_number() OVER (PARTITION BY lane ORDER BY nth, at, id) AS turn FROM due) d WHERE turn <= places
), taken AS (
  UPDATE roka_tasks.task t SET tries = tries + 1, silent = silent + 1, until = (SELECT m.until FROM mine m WHERE m.id = t.id), again = NULL, hold = (SELECT gen_random_uuid())
  WHERE t.id = ANY (ARRAY(SELECT id FROM mine))
  RETURNING t.id, t.name, t.input, t.cause, t.tries, t.so_far, t.silent, t.run, t.asked, t.batch, t.follows, t.turn, t.hold, t.since, t.trace
), paced AS (
  INSERT INTO roka_tasks.kind (name, last, next)
  SELECT k.name, $7, k.from_then + count(*) * k.apart * interval '1 microsecond' FROM kind k JOIN taken USING (name) WHERE k.apart IS NOT NULL OR k.in_all IS NOT NULL GROUP BY k.name, k.from_then, k.apart
  ON CONFLICT (name) DO UPDATE SET last = excluded.last, next = excluded.next
  RETURNING 1
)
SELECT t.id, t.name, t.input, t.cause, t.tries, t.so_far, t.silent, t.run, t.asked, t.batch, t.follows, t.turn,
  t.batch IS NOT NULL AND EXISTS (SELECT FROM roka_tasks.batch b WHERE b.id = t.batch AND b.cancelled_at IS NOT NULL) AS cancelled, t.hold, t.since, t.trace,
  CASE WHEN NOT EXISTS (SELECT FROM paced) THEN set_config('synchronous_commit', 'off', true) END
FROM taken t";

/// From when on something of each of these kinds is there, none before $4; and when the next of it may begin, by its pace. None of that
/// where a person has it wait, or as many as may be are under way: it is looked at again when one of them is done.
pub(crate) const NEXT: &str = "SELECT k.name, t.at, CASE WHEN l.paused_at IS NULL AND (k.in_all IS NULL OR (SELECT count(*) FROM roka_tasks.task o WHERE o.name = k.name AND NOT o.stopped AND o.until > $3::timestamptz) < k.in_all) THEN greatest(t.at, l.next) END
FROM unnest($1::text[], $2::bigint[], $4::timestamptz[]) AS k(name, in_all, first)
LEFT JOIN roka_tasks.kind l ON l.name = k.name
CROSS JOIN LATERAL (SELECT at FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until IS NULL AND at >= k.first ORDER BY at, id LIMIT 1) t";

/// How it stands with one kind of work.
#[derive(Clone, Debug, Record)]
pub struct Stands {
    pub name: String,
    /// So many could be done now; of more than a hundred thousand only so many are counted, here and in what follows.
    pub due: i64,
    /// For how many seconds the oldest of them has waited.
    pub oldest: f64,
    /// So many are put in for later, or are tried again then.
    pub later: i64,
    pub doing: i64,
    /// Not gone well, and tried again by themselves.
    pub failing: i64,
    /// Given up: each waits for a person.
    pub stopped: i64,
    /// Since when a person has it wait, who, and why.
    pub paused_at: Option<Timestamp>,
    pub paused_by: Option<Id<Account>>,
    pub paused_why: Option<String>,
}

/// Nothing is gone through that was done and is not cleared away yet: from where the last look got to for each kind, and what came since.
const STAND: &str = "WITH was AS MATERIALIZED (
  SELECT coalesce(l.seen, 0) AS seen, coalesce(l.ended, '-infinity') AS ended, l.names, l.firsts FROM (SELECT) one LEFT JOIN roka_tasks.look l ON true
), news AS MATERIALIZED (
  SELECT t.* FROM was CROSS JOIN LATERAL (
    SELECT id, name, at, failed FROM roka_tasks.task WHERE id > was.seen AND NOT stopped AND until IS NULL
    UNION SELECT id, name, at, failed FROM roka_tasks.task WHERE came > was.seen AND NOT stopped AND until IS NULL
  ) t
)
SELECT k.name, t.due, coalesce(greatest(extract(epoch FROM $2 - t.first), 0), 0)::float8 AS oldest, t.later, t.doing, t.failing,
  (SELECT count(*) FROM roka_tasks.task s WHERE s.stopped AND s.name = k.name) AS stopped, l.paused_at, l.paused_by, l.paused_why
FROM was CROSS JOIN unnest($1::text[]) AS k(name) LEFT JOIN roka_tasks.kind l ON l.name = k.name
LEFT JOIN LATERAL (SELECT f.first FROM unnest(was.names, was.firsts) AS f(name, first) WHERE f.name = k.name) f ON true
CROSS JOIN LATERAL (
  SELECT count(*) FILTER (WHERE until IS NULL AND at <= $2 OR until <= $2) AS due, count(*) FILTER (WHERE until IS NULL AND at > $2) AS later, count(*) FILTER (WHERE until > $2) AS doing,
    count(*) FILTER (WHERE failed IS NOT NULL) AS failing, min(at) FILTER (WHERE until IS NULL AND at <= $2 OR until <= $2) AS first
  FROM (
    (SELECT at, until, failed FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until IS NULL AND at >= f.first ORDER BY at, id LIMIT 100000)
    UNION ALL SELECT at, NULL, failed FROM news WHERE name = k.name AND (f.first IS NULL OR at < f.first)
    UNION ALL SELECT at, until, failed FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND until >= was.ended
  ) t
) t
ORDER BY k.name";

/// What asks how it stands with these kinds now, wherever it is asked from.
pub(crate) fn stand_of<'a>(
    names: &'a Vec<&'static str>,
    now: &'a Timestamp,
) -> (&'static str, [&'a (dyn ToSql + Sync); 2]) {
    (STAND, [names, now])
}

impl Queue {
    /// How it stands with each kind of work this program does.
    pub async fn stand(&self, db: &Reader) -> Result<Vec<Stands>> {
        let (names, now) = (self.names(), db.now());
        let (sql, with) = stand_of(&names, &now);
        db.all(sql, &with).await
    }

    /// Has a kind of work wait, on all instances, until [`Queue::resume`]: what is under way ends as it would, and what is put in
    /// meanwhile waits with the rest.
    pub async fn pause(&self, tx: &Tx, name: &str, why: &str) -> Result<()> {
        self.knows(name).map_err(|_| Refusal::not_found())?;
        let (now, who) = (tx.now(), tx.caller().account);
        let sql = "INSERT INTO roka_tasks.kind AS k (name, paused_at, paused_by, paused_why) VALUES ($1, $2, $3, $4) ON CONFLICT (name) DO UPDATE SET paused_at = coalesce(k.paused_at, excluded.paused_at), paused_by = excluded.paused_by, paused_why = excluded.paused_why";
        tx.execute(sql, &[&name, &now, &who, &why]).await?;
        tx.note("name", name);
        tx.note("why", why);
        Ok(())
    }

    pub async fn resume(&self, tx: &Tx, name: &str, why: &str) -> Result<()> {
        self.knows(name).map_err(|_| Refusal::not_found())?;
        let sql = "UPDATE roka_tasks.kind SET paused_at = NULL, paused_by = NULL, paused_why = NULL WHERE name = $1";
        tx.execute(sql, &[&name]).await?;
        tx.note("name", name);
        tx.note("why", why);
        tx.wakes_from(tx.now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    #[test]
    fn in_no_while_more_begin_than_may() {
        for most in [1, 2, 3, 7, 19, 20, 21, 60, 100, 999, 5000] {
            for pace in [
                Pace::a_second(most),
                Pace::a_minute(most),
                Pace::an_hour(most),
            ] {
                let (apart, burst) = pace.apart();
                // The busiest while: the first begins as many as may at once, then one each time.
                let each = i64::try_from(pace.each.as_micros()).unwrap();
                let begun = burst + (each - 1) / apart;
                assert!(begun <= i64::from(most), "{pace:?}: {begun}");
                assert!(begun * 10 >= i64::from(most) * 9, "{pace:?}: only {begun}");
            }
        }
    }
}
