//! Many pieces of work put in as one: how far it is, to be stopped, and what is done when nothing of it is left. One long piece of
//! work is seen in the same way, as a batch of one.

use jiff::Timestamp;
use roka_core::{Account, Context, Id, Reader, Record, Result, Together, Topic, Tx};
use roka_database::Batch as Statements;
use roka_telemetry::Place;
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{About, Job, Put, Task};

/// Work put in together: what [`Id`]s of it are of.
#[derive(Debug)]
pub enum Batch {}

/// How far a batch is.
#[derive(Clone, Debug, Record)]
pub struct Progress {
    pub id: Id<Batch>,
    /// What it is, as whoever put it in called it: `billing.invoices`.
    pub name: String,
    /// Who put it in; none: the system.
    pub account_id: Option<Id<Account>>,
    pub at: Timestamp,
    pub total: i64,
    pub done: i64,
    /// Given up: each waits for a person, who may have it tried again.
    pub failed: i64,
    /// Not done and not to be done any more: the batch was cancelled, a person dropped them, or it is of a kind that waits for nobody
    /// ([`Task::WAITS`]).
    pub dropped: i64,
    pub doing: i64,
    /// Of those under way that go by steps, how many steps are done, and of how many.
    pub steps_done: i64,
    pub steps: i64,
    /// Since when nothing of it is under way or waits to be done by itself.
    pub ended: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    pub cancelled_by: Option<Id<Account>>,
    /// What came of it, where it said so ([`Job::gives`]): the file of an export.
    pub gives_kind: Option<String>,
    pub gives_id: Option<Uuid>,
}

const PROGRESS: &str = "SELECT b.id, b.name, b.account_id, b.at, b.total, b.total - b.dropped - t.there AS done, t.failed, b.dropped, t.doing, t.steps_done, t.steps, b.ended, b.cancelled_at, b.cancelled_by, b.gives_kind, b.gives_id
FROM roka_tasks.batch b CROSS JOIN LATERAL (
  SELECT count(*) AS there, count(*) FILTER (WHERE stopped) AS failed, count(*) FILTER (WHERE until > $1) AS doing,
    coalesce(sum(done), 0)::bigint AS steps_done, coalesce(sum(parts), 0)::bigint AS steps
  FROM roka_tasks.task WHERE batch = b.id
) t";

/// Ends each batch ($1; all, where it is none) of which nothing is left to be done by itself, at $2, and puts in what is to be done
/// then. Whoever did the last of it sees that there is none, for he looks after his own was committed; and a batch ends once.
pub(crate) const END: &str = "WITH over AS (
  UPDATE roka_tasks.batch b SET ended = $2
  WHERE b.ended IS NULL AND ($1::uuid IS NULL OR b.id = $1) AND NOT EXISTS (SELECT FROM roka_tasks.task t WHERE t.batch = b.id AND NOT t.stopped)
  RETURNING b.id, b.name, b.account_id, b.then_name, b.then_input, b.cancelled_at, b.turn
), next AS (
  INSERT INTO roka_tasks.task (name, input, account_id, cause, at, follows, turn)
  SELECT then_name, then_input, account_id, name, $2, id, turn FROM over WHERE then_name IS NOT NULL AND cancelled_at IS NULL
)
SELECT id FROM over";

/// Takes away one that is under way ($1, $2 whose it is) and whose batch was cancelled meanwhile.
pub(crate) const DROP_CANCELLED: &str = "WITH gone AS (
  DELETE FROM roka_tasks.task t USING roka_tasks.batch b WHERE t.id = $1 AND t.hold = $2 AND b.id = t.batch AND b.cancelled_at IS NOT NULL RETURNING b.id
)
UPDATE roka_tasks.batch b SET dropped = dropped + 1 FROM gone WHERE b.id = gone.id";

/// What changes when a batch gets on; by the id of an account, when that one puts in another.
pub(crate) fn topic(id: Uuid) -> Topic {
    Topic::new(format!("batch/{id}"))
}

/// One less there is to do. Looks whether that was the last, and says that it got on: after what became of it was committed, or two that
/// were the last at the same moment would each see the other.
pub(crate) async fn got_on(cx: &Context, batch: Uuid) -> Result<()> {
    let now = cx.now();
    let over = {
        let db = cx.write.get().await?;
        roka_database::rows(&db, END, &[&Some(batch), &now]).await?
    };
    cx.events.tell([topic(batch)]);
    if !over.is_empty() {
        cx.wake_from(now);
    }
    Ok(())
}

/// The same for what a transaction takes away: whoever did this finds it ended.
pub(crate) fn looks_after_commit(tx: &Tx, batches: Vec<Uuid>) {
    let cx = tx.context().clone();
    tx.after_commit_waiting(move || async move {
        for batch in batches {
            if let Err(error) = got_on(&cx, batch).await {
                tracing::warn!(%error, %batch, "whether a batch is over is looked at later");
            }
        }
    });
}

/// Sees to the batches whose last piece was done by a program that ended before it looked, and lets go of those that ended long ago.
pub async fn tidy(cx: &Context) -> Result<()> {
    let now = cx.now();
    let over = {
        let db = cx.write.get().await?;
        roka_database::rows(&db, END, &[&None::<Uuid>, &now]).await?
    };
    if !over.is_empty() {
        cx.wake_from(now);
    }
    let before = now - KEPT;
    roka_core::clear_out(cx, "roka_tasks.batch", "ended < $1", &[&before]).await
}

/// How long it can be seen that a batch ended, and how.
const KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(7 * 24);

/// A batch that is being put in: `tx.batch("billing.invoices").then(Mail { month })?.enqueue(invoices)?`.
#[must_use = "nothing is put in before `enqueue`"]
pub struct NewBatch<'a> {
    tx: &'a Tx,
    name: &'static str,
    then: Option<(&'static str, Json)>,
}

impl<'a> NewBatch<'a> {
    pub(crate) fn new(tx: &'a Tx, name: &'static str) -> Self {
        Self {
            tx,
            name,
            then: None,
        }
    }

    /// What is done once, when nothing of the batch is left to be done by itself; not where it was cancelled. [`Job::follows`] tells it
    /// how the batch went: some may have been given up, and wait for a person.
    pub fn then<T: Task>(mut self, task: &T) -> Result<Self> {
        self.tx.context().shared::<crate::Queue>()?.knows(T::NAME)?;
        self.then = Some((T::NAME, serde_json::to_value(task)?));
        Ok(self)
    }

    /// Puts them in with the commit. None of them has a key: such a one is done once for all who put it in, and is of no one batch.
    pub fn enqueue<T: Task>(self, tasks: impl IntoIterator<Item = T>) -> Result<Id<Batch>> {
        let (id, tx): (Id<Batch>, _) = (self.tx.new_id(), self.tx);
        let mut total = 0;
        for task in tasks {
            let mut put = Put::of(tx, &task, tx.now())?;
            if put.key.is_some() {
                return Err(anyhow::anyhow!("{} has a key, and is of no batch", T::NAME).into());
            }
            put.batch = Some(id.uuid());
            put.trace = put.trace.map(Place::apart);
            tx.together(put);
            total += 1;
        }
        let mut then = self.then;
        // Of none there is no last that would see to it.
        if total == 0
            && let Some((name, input)) = then.take()
        {
            tx.together(Put {
                name,
                key: None,
                input,
                account: tx.caller().account,
                cause: self.name.to_owned(),
                at: tx.now(),
                batch: None,
                follows: Some(id.uuid()),
                turn: roka_core::outside::turn(),
                trace: None,
            });
        }
        tx.together(Begun {
            id: id.uuid(),
            name: self.name,
            account: tx.caller().account,
            at: tx.now(),
            total,
            then,
            turn: roka_core::outside::turn(),
        });
        if let Some(account) = tx.caller().account {
            tx.changed(topic(account.uuid()));
        }
        tx.wakes_from(tx.now());
        Ok(id)
    }
}

/// A batch put in, until the commit.
struct Begun {
    id: Uuid,
    name: &'static str,
    account: Option<Id<Account>>,
    at: Timestamp,
    total: i64,
    then: Option<(&'static str, Json)>,
    turn: Option<i64>,
}

impl Together for Begun {
    const NAME: &'static str = "batches";

    fn into_batch(all: Vec<Self>, last: &mut Statements) {
        for one in all {
            let (then_name, then_input) = one.then.unzip();
            last.change(
                "batch",
                Some(1),
                "INSERT INTO roka_tasks.batch (id, name, account_id, at, total, then_name, then_input, ended, turn) VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $5::bigint = 0 THEN $4::timestamptz END, coalesce($8::bigint, roka.outside_turn()))",
                vec![
                    Box::new(one.id),
                    Box::new(one.name),
                    Box::new(one.account),
                    Box::new(one.at),
                    Box::new(one.total),
                    Box::new(then_name),
                    Box::new(then_input),
                    Box::new(one.turn),
                ],
            );
        }
    }
}

/// How far a batch is, and to have it stop. Whoever asks says first who may.
pub trait Batches {
    /// None: there is none, or it ended more than a week ago.
    fn progress(&self, id: Id<Batch>) -> impl Future<Output = Result<Option<Progress>>> + Send;
    /// Those somebody put in, the newest first.
    fn batches_of(
        &self,
        account: Id<Account>,
    ) -> impl Future<Output = Result<Vec<Progress>>> + Send;
}

impl Batches for Reader {
    async fn progress(&self, id: Id<Batch>) -> Result<Option<Progress>> {
        self.watch(topic(id.uuid()));
        let sql = format!("{PROGRESS} WHERE b.id = $2");
        self.maybe(&sql, &[&self.now(), &id]).await
    }

    async fn batches_of(&self, account: Id<Account>) -> Result<Vec<Progress>> {
        let sql = format!("{PROGRESS} WHERE b.account_id = $2 ORDER BY b.at DESC, b.id LIMIT 200");
        self.watch(topic(account.uuid()));
        let all: Vec<Progress> = self.all(&sql, &[&self.now(), &account]).await?;
        for one in &all {
            self.watch(topic(one.id.uuid()));
        }
        Ok(all)
    }
}

/// Has a batch stop: what waits of it goes, also what waits for a person, and what is under way stops at its next step, or where it
/// would be tried again. Gives whether there was anything left to stop.
pub async fn cancel(tx: &Tx, id: Id<Batch>) -> Result<bool> {
    let (now, who) = (tx.now(), tx.caller().account);
    let sql = "UPDATE roka_tasks.batch SET cancelled_at = $2, cancelled_by = $3 WHERE id = $1 AND ended IS NULL AND cancelled_at IS NULL";
    if tx.execute(sql, &[&id, &now, &who]).await? == 0 {
        return Ok(false);
    }
    let sql = "WITH gone AS (DELETE FROM roka_tasks.task WHERE batch = $1 AND (until IS NULL OR until <= $2) RETURNING 1) UPDATE roka_tasks.batch SET dropped = dropped + (SELECT count(*) FROM gone) WHERE id = $1";
    tx.execute(sql, &[&id, &now]).await?;
    tx.changed(crate::UNWELL);
    tx.note("batch", id.to_string());
    looks_after_commit(tx, vec![id.uuid()]);
    Ok(true)
}

impl Job {
    /// How the batch went that this is done after ([`NewBatch::then`]); none where it is done after none.
    pub async fn follows(&self) -> Result<Option<Progress>> {
        let Some(batch) = self.0.follows else {
            return Ok(None);
        };
        self.read().await?.progress(Id::from(batch)).await
    }

    /// Says what came of the batch this is of, or is done after: the file of an export, for a page to lead there.
    pub async fn gives(&self, tx: &Tx, what: About) -> Result<()> {
        let Some(batch) = self.0.batch.or(self.0.follows) else {
            return Err(anyhow::anyhow!("{} is of no batch", self.name()).into());
        };
        let sql = "UPDATE roka_tasks.batch SET gives_kind = $2, gives_id = $3 WHERE id = $1";
        tx.execute(sql, &[&batch, &what.kind, &what.id]).await?;
        tx.changed(topic(batch));
        Ok(())
    }
}
