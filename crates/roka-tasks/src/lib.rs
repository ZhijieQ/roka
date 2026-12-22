//! Work that is not done on the spot: a letter, a report, a call to another system. It is written down in the transaction that
//! wants it, so that it is there when that is committed and not when it is not, and done afterwards by whichever instance has a
//! place for it. One that was stopped in the middle leaves it to another: it may be done twice, and has to bear that.

extern crate roka_core as roka;

mod job;
mod queue;

pub use job::{Job, away, not_called, outcome};
pub use queue::{Failing, Late, Queue, Stopped, stopped};
pub use roka_calls::{Failed, No, Side};

use std::{future::Future, time::Duration};

use jiff::Timestamp;
use roka_core::{Id, Resource, Result, Tx};
use serde::{Serialize, de::DeserializeOwned};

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
}

impl Lane {
    pub const ALL: [Self; 4] = [Self::Io, Self::Memory, Self::Cpu, Self::Heavy];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Io => "io",
            Self::Memory => "memory",
            Self::Cpu => "cpu",
            Self::Heavy => "heavy",
        }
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
const PUT_IN: &str = "INSERT INTO roka_tasks.task AS t (name, input, account_id, cause, at, key) VALUES ($1, $2, $3, $4, $5, $6)
ON CONFLICT (name, key) WHERE key IS NOT NULL DO UPDATE SET
  again = CASE WHEN t.doing THEN least(t.again, excluded.at) END,
  at = CASE WHEN t.stopped THEN excluded.at WHEN t.doing OR t.tries > 0 THEN t.at ELSE least(t.at, excluded.at) END,
  tries = CASE WHEN t.stopped THEN 0 ELSE t.tries END,
  failed = CASE WHEN NOT t.stopped THEN t.failed END,
  refusal = CASE WHEN NOT t.stopped THEN t.refusal END,
  away = CASE WHEN NOT t.stopped THEN t.away END,
  since = CASE WHEN NOT t.stopped THEN t.since END,
  stopped = false";

/// Putting work in: `tx.enqueue(SendReceipt { order })`.
pub trait Enqueue {
    /// To be done as soon as this is committed.
    fn enqueue<T: Task>(&self, task: T) -> Result<()>;
    /// To be done at this moment, or as soon after as there is a place.
    fn enqueue_at<T: Task>(&self, task: T, at: Timestamp) -> Result<()>;
}

impl Enqueue for Tx {
    fn enqueue<T: Task>(&self, task: T) -> Result<()> {
        self.enqueue_at(task, self.now())
    }

    fn enqueue_at<T: Task>(&self, task: T, at: Timestamp) -> Result<()> {
        self.context().shared::<Queue>()?.knows(T::NAME)?;
        let (key, input) = (task.key(), serde_json::to_value(&task)?);
        let (account, cause) = (self.caller().account, self.action().to_owned());
        self.with_commit(|last| {
            last.change(
                format!("task {}", T::NAME),
                Some(1),
                PUT_IN,
                vec![
                    Box::new(T::NAME),
                    Box::new(input),
                    Box::new(account),
                    Box::new(cause),
                    Box::new(at),
                    Box::new(key),
                ],
            );
        });
        self.wakes();
        Ok(())
    }
}

/// The tables of the queue.
pub const MIGRATIONS: roka_core::Migrations = roka_core::migrations!("migrations", "tasks");
