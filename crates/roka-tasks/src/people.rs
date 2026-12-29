//! What of the queue people see and see to: what waits for one of them, and what does not go well.

use jiff::{SignedDuration, Timestamp};
use roka_core::{Reader, Record, Result, Tx};
use serde::Serialize;
use serde_json::Value as Json;
use tokio_postgres::types::ToSql;

use crate::{
    About, Queue,
    batch::looks_after_commit,
    measured::{NOBODY, UNKNOWN},
};

/// A piece of work that waits for a person: given up, or of a kind this program does not know, so that nobody takes it up.
#[derive(Clone, Debug, Serialize, Record)]
pub struct Stopped {
    pub id: i64,
    pub name: String,
    pub input: Json,
    pub failed: String,
    /// What refused it, where that was it ([`roka_core::Refusal`]).
    pub refusal: Option<Json>,
    /// The other system that could not be reached, where that was it.
    pub away: Option<String>,
    pub at: Timestamp,
}

/// A piece of work that did not go well and is tried again by itself.
#[derive(Clone, Debug, Serialize, Record)]
pub struct Failing {
    pub id: i64,
    pub name: String,
    pub input: Json,
    pub failed: String,
    /// The other system that could not be reached, where that was it.
    pub away: Option<String>,
    /// Since when it has not gone well.
    pub since: Timestamp,
    /// So often it was tried; what the other side was too far down for is none.
    pub tries: i64,
    /// When it is tried again; none while it is.
    pub next: Option<Timestamp>,
}

/// Which rows wait for a person: $1 are the kinds this program knows, $2 since when one it does not know has been due.
const WAITS: &str = "stopped OR ((until IS NULL AND at <= $2 OR until <= $2) AND name <> ALL ($1))";

/// What is told when something waits for a person, or does no more, or goes well again that did not for [`LONG`].
pub const UNWELL: &str = "roka.tasks.unwell";
/// What is tried again by itself is looked at by a person once it has not gone well for so long.
pub const LONG: SignedDuration = SignedDuration::from_mins(30);

impl Queue {
    /// What waits for a person, the oldest first.
    pub async fn stopped(&self, db: &Reader) -> Result<Vec<Stopped>> {
        let sql = format!(
            "SELECT id, name, input, CASE WHEN stopped THEN coalesce(failed, '') ELSE '{UNKNOWN}' END AS failed, CASE WHEN stopped THEN refusal END AS refusal, CASE WHEN stopped THEN away END AS away, at FROM roka_tasks.task WHERE {WAITS} ORDER BY id LIMIT 1000"
        );
        db.all(&sql, &[&self.names(), &(db.now() - NOBODY)]).await
    }

    /// What did not go well and is tried again by itself, what has gone wrong longest first.
    pub async fn failing(&self, db: &Reader) -> Result<Vec<Failing>> {
        let sql = "SELECT id, name, input, failed, away, since, tries, CASE WHEN until IS NULL THEN at END AS next FROM roka_tasks.task WHERE failed IS NOT NULL AND NOT stopped AND name = ANY ($1) ORDER BY since, id LIMIT 1000";
        db.all(sql, &[&self.names()]).await
    }

    /// The record one of a kind is about, where the kind says so and what it was given can still be read.
    pub fn about(&self, name: &str, input: &Json) -> Option<About> {
        (self.kinds.get(name)?.about)(input.clone())
    }

    /// Has one that waits for a person tried again, from the last part of it that was done, or takes it away; with why, in the
    /// audit. One that is tried again by itself later is tried now; it cannot be taken away while it is. Gives whether it was
    /// there.
    pub async fn resolve(&self, tx: &Tx, id: i64, again: bool, why: &str) -> Result<bool> {
        let gone = self
            .resolved(tx, "id", &[id].as_slice(), again, why)
            .await?;
        let Some(Resolved { name, .. }) = gone.into_iter().next() else {
            return Ok(false);
        };
        tx.note("task", id);
        tx.note("name", name);
        Ok(true)
    }

    /// The same for all of a kind: what the other side being down for a day left behind. Gives how many there were.
    pub async fn resolve_all(&self, tx: &Tx, name: &str, again: bool, why: &str) -> Result<i64> {
        let gone = self
            .resolved(tx, "name", &[name].as_slice(), again, why)
            .await?;
        let Some(Resolved { name, many, .. }) = gone.into_iter().next() else {
            return Ok(0);
        };
        tx.note("tasks", many);
        tx.note("name", name);
        Ok(many)
    }

    /// The same for some of them, each of whatever kind: what one page shows as one. Gives how many were there still.
    pub async fn retry_these(&self, tx: &Tx, ids: &[i64], why: &str) -> Result<i64> {
        let gone = self.resolved(tx, "id", &ids, true, why).await?;
        // Those that were gone by then are not said to have been tried again.
        if !gone.is_empty() {
            let mut done: Vec<i64> = gone.iter().flat_map(|of| of.ids.clone()).collect();
            done.sort_unstable();
            tx.note("tasks", done);
            let names: Vec<&str> = gone.iter().map(|of| of.name.as_str()).collect();
            tx.note("names", names);
        }
        Ok(gone.iter().map(|of| of.many).sum())
    }

    /// Those whose `by` is one of these, by kind.
    async fn resolved(
        &self,
        tx: &Tx,
        by: &str,
        of: &(dyn ToSql + Sync),
        again: bool,
        why: &str,
    ) -> Result<Vec<Resolved>> {
        let (does, which) = if again {
            (
                "UPDATE roka_tasks.task SET stopped = false, until = NULL, hold = NULL, tries = 0, silent = 0, asked = '{}', at = $4",
                format!("{WAITS} OR (failed IS NOT NULL AND until IS NULL AND at > $4)"),
            )
        } else {
            ("DELETE FROM roka_tasks.task", WAITS.to_owned())
        };
        // Of a whole kind there may be very many: which they were is not said.
        // Those taken away are no more to be done of their batches.
        let less = if again {
            ""
        } else {
            ", less AS (UPDATE roka_tasks.batch b SET dropped = dropped + l.many FROM (SELECT batch, count(*) AS many FROM gone WHERE batch IS NOT NULL GROUP BY batch) l WHERE b.id = l.batch)"
        };
        let ids = if by == "id" {
            "array_agg(id)"
        } else {
            "'{}'::bigint[]"
        };
        let sql = format!(
            "WITH these AS MATERIALIZED (SELECT id FROM roka_tasks.task WHERE {by} = ANY ($3) AND ({which}) AND $4::timestamptz IS NOT NULL ORDER BY id FOR UPDATE), gone AS ({does} WHERE id IN (SELECT id FROM these) RETURNING id, name, batch){less} SELECT name, count(*) AS many, {ids} AS ids, coalesce(array_agg(DISTINCT batch) FILTER (WHERE batch IS NOT NULL), '{{}}') AS batches FROM gone GROUP BY name ORDER BY name"
        );
        let now = tx.now();
        let gone: Vec<Resolved> = tx
            .all(&sql, &[&self.names(), &(now - NOBODY), of, &now])
            .await?;
        if !gone.is_empty() {
            tx.changed(UNWELL);
            tx.note("why", why);
            tx.wakes_from(now);
            let mut batches: Vec<_> = gone.iter().flat_map(|of| of.batches.clone()).collect();
            batches.sort_unstable();
            batches.dedup();
            looks_after_commit(tx, batches);
        }
        Ok(gone)
    }
}

/// What waited for a person and does no more: of which kind, and how many.
#[derive(Record)]
struct Resolved {
    name: String,
    many: i64,
    ids: Vec<i64>,
    batches: Vec<uuid::Uuid>,
}
