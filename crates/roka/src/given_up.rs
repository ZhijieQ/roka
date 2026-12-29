//! The routes by which the people who run a system look after the work that does not go well: what it gave up and waits for a
//! person, tried again or let go; and what it still tries again by itself, so that nobody learns of it only when that ends.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{Permission, Reader, Record, Refusal, Result, Schema, Tx};
use roka_tasks::{LONG, Queue, UNWELL};
use roka_web::{Glance, Json, Module, Path, get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::rounds::Rounds;

/// To look after the work the system gave up: over everything or not at all.
pub const MANAGE_TASKS: Permission = Permission::new(
    "tasks.manage",
    "Look after what the system does by itself: what it does by the clock, and the work it gave up",
);

pub(crate) fn module() -> Module {
    let module = Module::new("tasks").topics(&[UNWELL]);
    let module = module.glance(Glance::new("tasks.unwell", MANAGE_TASKS, unwell));
    module.routes([
        get("/api/tasks/stopped", MANAGE_TASKS, stopped).live(),
        get("/api/tasks/failing", MANAGE_TASKS, failing).live(),
        post("/api/tasks/{id}/retry", MANAGE_TASKS, retry)
            .always("what was begun is brought to its end")
            .named("retry"),
        post("/api/tasks/retry", MANAGE_TASKS, retry_these)
            .always("what was begun is brought to its end")
            .named("retry_these"),
        post("/api/tasks/{id}/drop", MANAGE_TASKS, let_go)
            .always("what was begun is brought to its end")
            .named("drop")
            .confirmed(),
    ])
}

/// A piece of work that waits for a person. What it was given stays out: that of a letter has the link in it.
#[derive(Serialize, Schema)]
#[schema(name = "TaskWaits")]
struct Waits {
    id: i64,
    /// `mail`.
    name: String,
    /// When it was due.
    at: Timestamp,
    /// What went wrong the last time, in the words of the program.
    failed: String,
    /// What refused it, where that was it: by this a page says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<Refusal>,
    /// The other system that could not be reached or did not answer as it should, by its name, where that was it: by this a page says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    away: Option<String>,
    /// The record it is about; left out where nothing says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    record_id: Option<Uuid>,
}

#[derive(Serialize, Schema)]
#[schema(name = "TasksThatWait")]
struct AllThatWait {
    data: Vec<Waits>,
}

async fn stopped(db: Reader) -> Result<Json<AllThatWait>> {
    db.require_everywhere(MANAGE_TASKS)?;
    db.watch(UNWELL);
    let queue: Arc<Queue> = db.shared()?;
    let all = queue.stopped(&db).await?.into_iter();
    let data = all.map(|one| {
        let about = queue.about(&one.name, &one.input);
        Waits {
            kind: about.map(|about| about.kind.to_owned()),
            record_id: about.map(|about| about.id),
            id: one.id,
            name: one.name,
            at: one.at,
            failed: one.failed,
            refusal: one.refusal.and_then(|no| serde_json::from_value(no).ok()),
            away: one.away,
        }
    });
    Ok(Json(AllThatWait {
        data: data.collect(),
    }))
}

/// Work that did not go well and is tried again by itself.
#[derive(Serialize, Schema)]
#[schema(name = "TaskFails")]
struct Fails {
    /// By which it is tried at once; left out of what is done at its times, which is no single piece of work.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<i64>,
    name: String,
    /// Since when it has not gone well.
    since: Timestamp,
    /// So often it was tried since then.
    tries: i64,
    /// When it is tried again; none while it is.
    next: Option<Timestamp>,
    /// What went wrong the last time, in the words of the program.
    failed: String,
    /// The other system that could not be reached or did not answer as it should, by its name, where that was it: by this a page says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    away: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    record_id: Option<Uuid>,
}

#[derive(Serialize, Schema)]
#[schema(name = "TasksThatFail")]
struct AllThatFail {
    data: Vec<Fails>,
}

/// What is done at its times and has not gone well since.
#[derive(Record)]
struct Failed {
    name: String,
    since: Timestamp,
    tries: i64,
    next: Option<Timestamp>,
    failed: String,
    away: Option<String>,
}

/// The rounds first, of which there are few, then the tasks, each by since when.
async fn failing(db: Reader) -> Result<Json<AllThatFail>> {
    db.require_everywhere(MANAGE_TASKS)?;
    db.watch(UNWELL);
    Ok(Json(AllThatFail {
        data: all_failing(&db).await?,
    }))
}

async fn all_failing(db: &Reader) -> Result<Vec<Fails>> {
    let (queue, rounds): (Arc<Queue>, Arc<Rounds>) = (db.shared()?, db.shared()?);
    let known: Vec<&str> = rounds.all.iter().map(|job| job.name).collect();
    let sql = "SELECT name, since, tries, CASE WHEN until IS NULL THEN at END AS next, failed, away FROM roka.round WHERE failed IS NOT NULL AND name = ANY ($1) ORDER BY since, name";
    let rounds: Vec<Failed> = db.all(sql, &[&known]).await?;
    let rounds = rounds.into_iter().map(|one| Fails {
        id: None,
        name: one.name,
        since: one.since,
        tries: one.tries,
        next: one.next,
        failed: one.failed,
        away: one.away,
        kind: None,
        record_id: None,
    });
    let tasks = queue.failing(db).await?.into_iter().map(|one| {
        let about = queue.about(&one.name, &one.input);
        Fails {
            kind: about.map(|about| about.kind.to_owned()),
            record_id: about.map(|about| about.id),
            id: Some(one.id),
            name: one.name,
            since: one.since,
            tries: one.tries,
            next: one.next,
            failed: one.failed,
            away: one.away,
        }
    });
    Ok(rounds.chain(tasks).collect())
}

/// Work a person has to look at.
#[derive(Serialize, Schema)]
#[schema(name = "TaskUnwell")]
struct Unwell {
    /// Left out of what is done at its times, which is no single piece of work.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<i64>,
    name: String,
    /// When it was due, or since when it has not gone well.
    since: Timestamp,
    /// Of what sort of record it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

#[derive(Serialize, Schema)]
#[schema(name = "TasksUnwell")]
struct AllUnwell {
    /// What waits for a person.
    stopped: Vec<Unwell>,
    /// What is tried again by itself, and has not gone well for half an hour.
    failing: Vec<Unwell>,
}

async fn unwell(db: Reader) -> Result<AllUnwell> {
    db.require_everywhere(MANAGE_TASKS)?;
    db.watch(UNWELL);
    let queue: Arc<Queue> = db.shared()?;
    let stopped = queue.stopped(&db).await?.into_iter().map(|one| Unwell {
        kind: queue
            .about(&one.name, &one.input)
            .map(|about| about.kind.to_owned()),
        id: Some(one.id),
        name: one.name,
        since: one.at,
    });
    let long = db.now() - LONG;
    let (failing, not_yet): (Vec<_>, Vec<_>) = all_failing(&db)
        .await?
        .into_iter()
        .partition(|one| one.since <= long);
    if let Some(next) = not_yet.iter().map(|one| one.since).min() {
        db.holds_until(next + LONG);
    }
    let failing = failing.into_iter().map(|one| Unwell {
        id: one.id,
        name: one.name,
        since: one.since,
        kind: one.kind,
    });
    Ok(AllUnwell {
        stopped: stopped.collect(),
        failing: failing.collect(),
    })
}

#[derive(Deserialize, Schema)]
#[schema(name = "TaskWhy")]
struct Why {
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

async fn retry(tx: Tx, Path(id): Path<i64>, Json(input): Json<Why>) -> Result<()> {
    resolve(&tx, id, true, &input.why).await
}

#[derive(Deserialize, Schema)]
#[schema(name = "TasksChosen")]
struct These {
    #[check(items = 1..=1000)]
    ids: Vec<i64>,
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

#[derive(Serialize, Schema)]
#[schema(name = "TasksRetried")]
struct Retried {
    /// How many were there still: one that went well meanwhile is left alone.
    retried: i64,
}

/// What stopped for one reason goes on together, once that is mended.
async fn retry_these(tx: Tx, Json(input): Json<These>) -> Result<Json<Retried>> {
    tx.require_everywhere(MANAGE_TASKS)?;
    let queue: Arc<Queue> = tx.shared()?;
    let retried = queue.retry_these(&tx, &input.ids, &input.why).await?;
    Ok(Json(Retried { retried }))
}

async fn let_go(tx: Tx, Path(id): Path<i64>, Json(input): Json<Why>) -> Result<()> {
    resolve(&tx, id, false, &input.why).await
}

async fn resolve(tx: &Tx, id: i64, again: bool, why: &str) -> Result<()> {
    tx.require_everywhere(MANAGE_TASKS)?;
    let queue: Arc<Queue> = tx.shared()?;
    if queue.resolve(tx, id, again, why).await? {
        Ok(())
    } else {
        Err(Refusal::not_found().into())
    }
}
