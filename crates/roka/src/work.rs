//! The routes by which it is seen how work gets on: what somebody put in as one, for him and for the people who run the system, and to
//! stop it; and for those people how it stands with each kind of work, and to have a kind wait.

use std::{sync::Arc, time::Duration};

use jiff::Timestamp;
use roka_core::{Account, Id, Reader, Refusal, Result, Round, Schema, Tx};
use roka_tasks::{Batch, Batches, Progress, Queue, Stands, cancel, tidy};
use roka_web::{Json, Module, Path, SIGNED_IN, get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::MANAGE_TASKS;

pub(crate) fn module() -> Module {
    Module::new("tasks")
        .routes([
            get("/api/batches", SIGNED_IN, mine).live(),
            get("/api/batches/{id}", SIGNED_IN, one).live(),
            post("/api/batches/{id}/cancel", SIGNED_IN, stop)
                .always("what was begun is brought to its end")
                .named("cancel_batch"),
            get("/api/tasks/kinds", MANAGE_TASKS, kinds),
            post("/api/tasks/kinds/{name}/pause", MANAGE_TASKS, pause)
                .always("what was begun is brought to its end")
                .named("pause"),
            post("/api/tasks/kinds/{name}/resume", MANAGE_TASKS, resume)
                .always("what was begun is brought to its end")
                .named("resume"),
        ])
        .round(
            Round::every(Duration::from_mins(1), "tasks.batches", async |due| {
                tidy(due.context()).await
            })
            .at_least_every(Duration::from_mins(5)),
        )
}

/// How far work is that was put in as one.
#[derive(Serialize, Schema)]
#[schema(name = "BatchSeen")]
struct Seen {
    id: Id<Batch>,
    /// What it is: `billing.invoices`. By this a page says it.
    name: String,
    /// Who put it in; none: the system.
    account_id: Option<Id<Account>>,
    at: Timestamp,
    total: i64,
    done: i64,
    /// Given up: each waits for a person, who may have it tried again.
    failed: i64,
    /// Not done, and not to be done any more.
    dropped: i64,
    doing: i64,
    /// Of those under way that go by steps, how many steps are done, and of how many.
    steps_done: i64,
    steps: i64,
    /// Since when nothing of it is left to be done by itself.
    ended: Option<Timestamp>,
    cancelled_at: Option<Timestamp>,
    cancelled_by: Option<Id<Account>>,
    /// The record that came of it: the file of an export.
    #[serde(skip_serializing_if = "Option::is_none")]
    gives_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gives_id: Option<Uuid>,
}

impl From<Progress> for Seen {
    fn from(of: Progress) -> Self {
        Self {
            id: of.id,
            name: of.name,
            account_id: of.account_id,
            at: of.at,
            total: of.total,
            done: of.done,
            failed: of.failed,
            dropped: of.dropped,
            doing: of.doing,
            steps_done: of.steps_done,
            steps: of.steps,
            ended: of.ended,
            cancelled_at: of.cancelled_at,
            cancelled_by: of.cancelled_by,
            gives_kind: of.gives_kind,
            gives_id: of.gives_id,
        }
    }
}

#[derive(Serialize, Schema)]
struct Mine {
    data: Vec<Seen>,
}

/// What the caller put in himself in the last days, the newest first.
async fn mine(db: Reader) -> Result<Json<Mine>> {
    let me = db.caller().account.ok_or_else(Refusal::not_found)?;
    let all = db.batches_of(me).await?.into_iter();
    Ok(Json(Mine {
        data: all.map(Seen::from).collect(),
    }))
}

/// One that the caller put in, or that he looks after.
async fn his(db: &Reader, id: Id<Batch>) -> Result<Progress> {
    let of = db.progress(id).await?.ok_or_else(Refusal::not_found)?;
    if of.account_id.is_none() || of.account_id != db.caller().account {
        db.require_everywhere(MANAGE_TASKS)
            .map_err(|_| Refusal::not_found())?;
    }
    Ok(of)
}

async fn one(db: Reader, Path(id): Path<Id<Batch>>) -> Result<Json<Seen>> {
    Ok(Json(his(&db, id).await?.into()))
}

/// Stops it: what waits of it is not done any more, and what is under way ends where it can. One that is over already is left alone.
async fn stop(tx: Tx, Path(id): Path<Id<Batch>>) -> Result<()> {
    his(&tx, id).await?;
    cancel(&tx, id).await?;
    Ok(())
}

/// How it stands with one kind of work.
#[derive(Serialize, Schema)]
struct Kind {
    /// `mail`.
    name: String,
    /// So many could be done now. More than a hundred thousand are not counted, here and in what follows.
    due: i64,
    /// For how many seconds the oldest of them has waited.
    oldest: f64,
    /// So many are put in for later, or are tried again then.
    later: i64,
    doing: i64,
    /// Not gone well, and tried again by themselves.
    failing: i64,
    /// Given up: each waits for a person.
    stopped: i64,
    /// Since when a person has it wait, who, and why.
    paused_at: Option<Timestamp>,
    paused_by: Option<Id<Account>>,
    paused_why: Option<String>,
}

impl From<Stands> for Kind {
    fn from(of: Stands) -> Self {
        Self {
            name: of.name,
            due: of.due,
            oldest: of.oldest,
            later: of.later,
            doing: of.doing,
            failing: of.failing,
            stopped: of.stopped,
            paused_at: of.paused_at,
            paused_by: of.paused_by,
            paused_why: of.paused_why,
        }
    }
}

#[derive(Serialize, Schema)]
struct AllKinds {
    data: Vec<Kind>,
}

async fn kinds(db: Reader) -> Result<Json<AllKinds>> {
    db.require_everywhere(MANAGE_TASKS)?;
    let queue: Arc<Queue> = db.shared()?;
    let all = queue.stand(&db).await?.into_iter();
    Ok(Json(AllKinds {
        data: all.map(Kind::from).collect(),
    }))
}

#[derive(Deserialize, Schema)]
struct Why {
    /// For the audit, and for whoever sees that it waits.
    #[check(length = 1..=1000)]
    why: String,
}

/// Has a kind of work wait, on all instances, until somebody lets it go on. What is under way ends as it would.
async fn pause(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    tx.require_everywhere(MANAGE_TASKS)?;
    let queue: Arc<Queue> = tx.shared()?;
    queue.pause(&tx, &name, &input.why).await
}

async fn resume(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    tx.require_everywhere(MANAGE_TASKS)?;
    let queue: Arc<Queue> = tx.shared()?;
    queue.resume(&tx, &name, &input.why).await
}
