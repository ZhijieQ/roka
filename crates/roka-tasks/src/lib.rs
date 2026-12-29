//! Work that is not done on the spot: a letter, a report, a call to another system. It is written down in the transaction that
//! wants it, so that it is there when that is committed and not when it is not, and done afterwards by whichever instance has a
//! place for it. One that was stopped in the middle leaves it to another: it may be done twice, and has to bear that.

extern crate roka_core as roka;

mod batch;
mod deadline;
mod job;
mod kinds;
mod look;
mod measured;
mod people;
mod places;
mod queue;
mod scratch;

pub use batch::{Batch, Batches, NewBatch, Progress, cancel, tidy};
pub use deadline::{
    Deadline, Deadlines, DueFirst, GO_ALONG, KEEPS_HOT, Length, ReadDeadlines, Remains,
    SetDeadline, Timed,
};
pub use job::{Job, away, given_back, not_called, outcome};
pub use kinds::{Pace, Stands};
pub use measured::Late;
pub use people::{Failing, LONG, Stopped, UNWELL};
pub use places::{Load, Places};
pub use queue::{Queue, Waits, stopped};
pub use roka_calls::{Failed, No, Side, Twice};
pub use scratch::Scratch;

use std::{future::Future, time::Duration};

use jiff::Timestamp;
use roka_core::{Account, Id, Resource, Result, Together, Tx};
use roka_database::Batch as Statements;
use roka_telemetry::Place;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use uuid::Uuid;

/// What a piece of work uses up while it is done. Each has so many places in an instance, so that none takes those of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    /// It waits for others: many at once.
    Io,
    /// It holds much at once, a large file: one or two at a time.
    Memory,
    /// It reckons: fewer at a time than there are cores. What it does belongs on a thread of its own (`spawn_blocking`).
    Cpu,
    /// It waits for a program that is slow itself.
    Heavy,
    /// Only some machines can do it: `Lane::Own("graphics")`. None takes it unless it is told to, and one kind may fill all its places.
    Own(&'static str),
}

impl Lane {
    pub const ALL: [Self; 4] = [Self::Io, Self::Memory, Self::Cpu, Self::Heavy];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Io => "io",
            Self::Memory => "memory",
            Self::Cpu => "cpu",
            Self::Heavy => "heavy",
            Self::Own(name) => name,
        }
    }

    pub fn is_own(self) -> bool {
        matches!(self, Self::Own(_))
    }

    pub fn wrong(self) -> Option<String> {
        let Self::Own(name) = self else {
            return None;
        };
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
        if name.is_empty() || name.len() > 60 || !name.chars().all(plain) {
            return Some(format!(
                "the kind of work {name:?} has another name than small letters, digits, - and _"
            ));
        }
        let taken = Self::ALL.iter().any(|lane| lane.as_str() == name);
        (taken || ["requests", "rounds"].contains(&name))
            .then(|| format!("the kind of work {name:?} has a name that is Roka's own"))
    }
}

/// The record a piece of work is about: `About::of(self.order)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct About {
    pub kind: &'static str,
    pub id: uuid::Uuid,
}

impl About {
    pub fn of<T: Resource>(id: Id<T>) -> Self {
        Self {
            kind: T::NAME,
            id: id.uuid(),
        }
    }
}

/// A kind of work, which holds what it needs to know: it is kept as JSON until it is done.
pub trait Task: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// `orders.send_receipt`. One that waits in the database is found by it.
    const NAME: &'static str;
    const LANE: Lane = Lane::Io;
    /// So many of it at once in an instance, where it is less than what a kind has anyway: three quarters of the places of its
    /// lane, so that one of which there is much, or that is slow, never keeps the others from being done.
    const AT_ONCE: usize = usize::MAX;
    /// So many of it at once over all instances, for another system that bears no more.
    const IN_ALL: Option<usize> = None;
    /// So many of it begin in a while over all instances, for another system that takes no more: `Some(Pace::a_minute(60))`. What is
    /// due beyond that waits, and is not late.
    const PACE: Option<Pace> = None;
    /// How long it may take, or one part of it ([`Job::step`]): after that another may take it up.
    const WITHIN: Duration = Duration::from_mins(1);
    /// How long to wait after each failure before it is tried again; after the last it waits for a person.
    const AGAIN: &'static [Duration] = &[
        Duration::from_mins(1),
        Duration::from_mins(5),
        Duration::from_mins(30),
        Duration::from_hours(2),
        Duration::from_hours(8),
    ];

    /// Given up, it waits here for a person to have it tried again or dropped (the command `tasks`). Not where what it does
    /// stands in a list of its own from which a person has it done again: it would wait in two places.
    const WAITS: bool = true;

    /// Where the same thing is not to be done twice over (this stock reckoned anew): what it is known by among its kind. Put in
    /// again, it is not there twice; put in while it is done, it is done once more after that. All that `run` needs to know has
    /// to follow from the key: what is given with a later one is not kept.
    fn key(&self) -> Option<String> {
        None
    }

    /// The record it is about: whoever looks after what was given up goes there from it.
    fn about(&self) -> Option<About> {
        None
    }

    /// Does it. An error is tried again later; a refusal (`check`, `refuse`) is not, for it gets no better by waiting.
    fn run(self, job: Job) -> impl Future<Output = Result<()>> + Send;

    /// What to do with the rest when it is given up for now, in the transaction that has it wait for a person. What goes wrong
    /// here is undone alone: it is given up all the same.
    fn gave_up(self, _tx: Tx) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }
}

/// One with a key that is there already is locked by this until the commit: who takes it up then finds what was committed with it.
/// They go in the order they are given in here, which is that of their keys.
const PUT_IN: &str = "INSERT INTO roka_tasks.task AS t (name, key, input, account_id, cause, at, batch, follows, turn, trace)
SELECT p.name, p.key, p.input, p.account_id, p.cause, p.at, p.batch, p.follows, coalesce(p.turn, (SELECT roka.outside_turn())), p.trace
FROM unnest($1::text[], $2::text[], $3::jsonb[], $4::uuid[], $5::text[], $6::timestamptz[], $7::uuid[], $8::uuid[], $9::bigint[], $10::bytea[]) WITH ORDINALITY AS p(name, key, input, account_id, cause, at, batch, follows, turn, trace, nth)
ORDER BY p.nth
ON CONFLICT (name, key) WHERE key IS NOT NULL DO UPDATE SET
  again = CASE WHEN t.until IS NOT NULL THEN least(t.again, excluded.at) END,
  at = CASE WHEN t.stopped THEN excluded.at WHEN t.until IS NOT NULL OR t.tries > 0 THEN t.at ELSE least(t.at, excluded.at) END,
  run = CASE WHEN t.stopped THEN excluded.run ELSE t.run END,
  tries = CASE WHEN t.stopped THEN 0 ELSE t.tries END,
  failed = CASE WHEN NOT t.stopped THEN t.failed END,
  refusal = CASE WHEN NOT t.stopped THEN t.refusal END,
  away = CASE WHEN NOT t.stopped THEN t.away END,
  since = CASE WHEN NOT t.stopped THEN t.since END,
  done = CASE WHEN NOT t.stopped THEN t.done END,
  parts = CASE WHEN NOT t.stopped THEN t.parts END,
  so_far = CASE WHEN NOT t.stopped THEN t.so_far END,
  asked = CASE WHEN t.stopped THEN '{}' ELSE t.asked END,
  turn = greatest(t.turn, excluded.turn),
  trace = CASE WHEN t.stopped THEN excluded.trace ELSE t.trace END,
  stopped = false";

/// One put in, until the commit.
struct Put {
    name: &'static str,
    key: Option<String>,
    input: Json,
    account: Option<Id<Account>>,
    cause: String,
    at: Timestamp,
    batch: Option<Uuid>,
    follows: Option<Uuid>,
    turn: Option<i64>,
    trace: Option<Place>,
}

impl Put {
    fn of<T: Task>(tx: &Tx, task: &T, at: Timestamp) -> Result<Self> {
        tx.context().shared::<Queue>()?.knows(T::NAME)?;
        Ok(Self {
            name: T::NAME,
            key: task.key(),
            input: serde_json::to_value(task)?,
            account: tx.caller().account,
            cause: tx.action().to_owned(),
            at,
            batch: None,
            follows: None,
            turn: roka_core::outside::turn(),
            trace: Place::here().map(|here| if at > tx.now() { here.apart() } else { here }),
        })
    }
}

impl Together for Put {
    const NAME: &'static str = "tasks";

    fn into_batch(mut all: Vec<Self>, last: &mut Statements) {
        // Those with a key by their keys: two transactions that put in the same ones come to them in the same order, and neither
        // waits for what the other waits for. The rest as they were put in.
        all.sort_by(|a, b| {
            let by = |put: &Self| put.key.as_ref().map(|_| put.name);
            (by(a), &a.key).cmp(&(by(b), &b.key))
        });
        // Put in twice in one transaction, it is there once, for the earlier of the two moments.
        all.dedup_by(|again, there| {
            let same = again.key.is_some() && (again.name, &again.key) == (there.name, &there.key);
            if same {
                there.at = there.at.min(again.at);
                there.turn = there
                    .turn
                    .zip(again.turn)
                    .map(|(one, other)| one.max(other));
            }
            same
        });
        let rows = all.len() as u64;
        let (mut names, mut keys, mut inputs) = (Vec::new(), Vec::new(), Vec::new());
        let (mut accounts, mut causes, mut moments) = (Vec::new(), Vec::new(), Vec::new());
        let (mut batches, mut follows, mut turns) = (Vec::new(), Vec::new(), Vec::new());
        let mut traces = Vec::new();
        for put in all {
            names.push(put.name);
            keys.push(put.key);
            inputs.push(put.input);
            accounts.push(put.account);
            causes.push(put.cause);
            moments.push(put.at);
            batches.push(put.batch);
            follows.push(put.follows);
            turns.push(put.turn);
            traces.push(put.trace.map(Place::to_bytes));
        }
        last.change(
            "tasks",
            Some(rows),
            PUT_IN,
            vec![
                Box::new(names),
                Box::new(keys),
                Box::new(inputs),
                Box::new(accounts),
                Box::new(causes),
                Box::new(moments),
                Box::new(batches),
                Box::new(follows),
                Box::new(turns),
                Box::new(traces),
            ],
        );
    }
}

/// Putting work in: `tx.enqueue(SendReceipt { order })`.
pub trait Enqueue {
    /// To be done as soon as this is committed.
    fn enqueue<T: Task>(&self, task: T) -> Result<()>;
    /// To be done at this moment, or as soon after as there is a place.
    fn enqueue_at<T: Task>(&self, task: T, at: Timestamp) -> Result<()>;
    /// Many put in as one, by a name that says what it is, which the pages have a text for: how far it is can be seen
    /// ([`Batches::progress`]), it can be stopped ([`cancel`]), and something may be done after it ([`NewBatch::then`]). One long piece
    /// of work is seen in the same way, as a batch of one.
    fn batch(&self, name: &'static str) -> NewBatch<'_>;
}

impl Enqueue for Tx {
    fn enqueue<T: Task>(&self, task: T) -> Result<()> {
        self.enqueue_at(task, self.now())
    }

    fn enqueue_at<T: Task>(&self, task: T, at: Timestamp) -> Result<()> {
        self.together(Put::of(self, &task, at)?);
        self.wakes_from(at);
        Ok(())
    }

    fn batch(&self, name: &'static str) -> NewBatch<'_> {
        NewBatch::new(self, name)
    }
}

/// The tables of the queue.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "tasks");
