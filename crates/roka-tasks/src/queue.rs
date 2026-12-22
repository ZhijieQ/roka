use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::anyhow;
use futures_util::{FutureExt, future::BoxFuture};
use jiff::{SignedDuration, Timestamp};
use opentelemetry::{KeyValue, global, metrics::Gauge};
use roka_core::{Action, Caller, Context, Error, Outcome, Reader, Record, Result, Tx};
use roka_database::{Batch, Got};
use serde::Serialize;
use serde_json::Value as Json;
use tokio::{sync::watch, task::JoinSet, time::Instant};
use tokio_postgres::types::ToSql;

use crate::{
    About, Job, Lane, Task,
    job::{GivenBack, Inner, away, not_called, until},
};

/// What is known of a kind of work.
struct Kind {
    lane: Lane,
    at_once: usize,
    within: Duration,
    again: &'static [Duration],
    waits: bool,
    run: Box<dyn Fn(Json, Job) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    gave_up: Box<dyn Fn(Json, Tx) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    about: fn(Json) -> Option<About>,
}

/// All kinds of work there are, by name.
#[derive(Default)]
pub struct Queue {
    kinds: BTreeMap<&'static str, Kind>,
}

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

/// Work that was due and that nobody has taken up for longer than it should wait.
#[derive(Clone, Debug, PartialEq)]
pub struct Late {
    /// A lane, or the kind of work where this program does not know it.
    pub what: String,
    pub due: i64,
    /// How long the oldest has waited, in seconds.
    pub oldest: f64,
    pub why: Cow<'static, str>,
}

/// How much there is to do in a lane.
#[derive(Clone, Copy, Debug, Default)]
struct Waiting {
    due: i64,
    oldest: f64,
    stopped: i64,
}

/// After so long in which work was due and nobody took it up, nobody will.
const NOBODY: SignedDuration = SignedDuration::from_mins(5);
/// It is looked again after so long whatever was heard: a word may be lost, and an instance may end with what it took.
const LOOKED: Duration = Duration::from_secs(5);
/// What is due and another instance is about to take, or somebody puts in again: it is looked again at once, but not without a rest.
const REST: Duration = Duration::from_millis(100);
/// Taken up so often on end without a word of how it went, it is what ends the program: it is not taken up again.
const SILENT: i64 = 3;
/// What is said of work of a kind the program does not know.
const UNKNOWN: &str = "this program has no such task";

/// One taken to be done now, as it stood when it was taken.
struct Taken {
    id: i64,
    name: &'static str,
    input: Json,
    cause: String,
    so_far: Json,
    tries: i64,
    /// Taken up so often since a word of it last came back, this time too.
    silent: i64,
}

impl Queue {
    pub fn add<T: Task>(&mut self) -> Result<(), String> {
        let kind = Kind {
            lane: T::LANE,
            at_once: T::AT_ONCE,
            within: T::WITHIN,
            again: T::AGAIN,
            waits: T::WAITS,
            run: Box::new(|input, job| Box::pin(async move { read::<T>(input)?.run(job).await })),
            gave_up: Box::new(|input, tx| {
                Box::pin(async move { read::<T>(input)?.gave_up(tx).await })
            }),
            about: |input| read::<T>(input).ok()?.about(),
        };
        match self.kinds.insert(T::NAME, kind) {
            None => Ok(()),
            Some(_) => Err(format!("the task {} is there twice", T::NAME)),
        }
    }

    pub(crate) fn knows(&self, name: &str) -> Result<()> {
        if self.kinds.contains_key(name) {
            return Ok(());
        }
        Err(anyhow!("the task {name} is not registered: Module::task").into())
    }

    /// Does all that is due, one after the other: what a test does. Says how many that was.
    pub async fn work(&self, cx: &Context) -> Result<usize> {
        let mut n = 0;
        while self.one(cx, None).await? {
            n += 1;
        }
        Ok(n)
    }

    /// Does the tasks of one kind that are due, one after the other: what a test does that wants those and not what they put in.
    pub async fn work_only(&self, cx: &Context, name: &str) -> Result<usize> {
        let mut n = 0;
        while self.one(cx, Some(name)).await? {
            n += 1;
        }
        Ok(n)
    }

    /// Does what is due in each lane, so many at once, until `stop` says so, and finishes what it took up. A lane that is not
    /// named is left to other instances.
    pub async fn run(
        self: &Arc<Self>,
        cx: &Context,
        most: &[(Lane, usize)],
        stop: &watch::Receiver<bool>,
    ) {
        let lanes = most.iter().map(|&(lane, places)| {
            let (this, cx, stop) = (self.clone(), cx.clone(), stop.clone());
            tokio::spawn(async move { this.lane(&cx, lane, places, stop).await })
        });
        for lane in lanes.collect::<Vec<_>>() {
            if let Err(error) = lane.await {
                tracing::error!(%error, "tasks");
            }
        }
    }

    /// One lane: takes as much of what is due as it has places for, in one statement, and looks again when a place is free, when
    /// something was put in, and when the next is due.
    async fn lane(
        self: Arc<Self>,
        cx: &Context,
        lane: Lane,
        places: usize,
        mut stop: watch::Receiver<bool>,
    ) {
        let mut woken = cx.woken.subscribe();
        let mut under_way = JoinSet::new();
        // By the task of this program that does it: one that is no more says only which it was.
        let mut doing = HashMap::<tokio::task::Id, &'static str>::new();
        while !*stop.borrow_and_update() {
            woken.borrow_and_update(); // what is put in from here on wakes it again
            let free = places - under_way.len();
            let mut wait = None;
            if free > 0 {
                let of = |name| doing.values().filter(|n| **n == name).count();
                let kinds = self.kinds.iter().filter(|(_, kind)| kind.lane == lane);
                let room = kinds
                    .map(|(name, kind)| {
                        let most = kind.at_once.min(places - places / 4).max(1);
                        (*name, most.saturating_sub(of(*name)).min(free))
                    })
                    .filter(|(_, room)| *room > 0)
                    .collect();
                match self.take(cx, room, free).await {
                    Ok((taken, next)) => {
                        if taken.len() < free {
                            wait = Some(next.map_or(LOOKED, |at| {
                                let until = Duration::try_from(at - cx.now()).unwrap_or_default();
                                until.clamp(REST, LOOKED)
                            }));
                        }
                        for one in taken {
                            let (this, cx, stop) = (self.clone(), cx.clone(), stop.clone());
                            let name = one.name;
                            let task = under_way.spawn(async move {
                                if let Err(error) = this.does(&cx, one, Some(stop)).await {
                                    // It is taken up again when it is no longer this instance's.
                                    tracing::error!(%error, task = name, "how a task went is not written down");
                                }
                            });
                            doing.insert(task.id(), name);
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, lane = lane.as_str(), "tasks");
                        wait = Some(Duration::from_secs(1));
                    }
                }
            }
            tokio::select! {
                _ = stop.changed() => {}
                _ = woken.changed(), if under_way.len() < places => {}
                Some(done) = under_way.join_next_with_id() => {
                    doing.remove(&done.map_or_else(|error| error.id(), |(id, ())| id));
                }
                () = tokio::time::sleep(wait.unwrap_or(LOOKED)), if wait.is_some() => {}
            }
        }
        while under_way.join_next().await.is_some() {}
    }

    /// Does one of what is due, of any lane.
    async fn one(&self, cx: &Context, name: Option<&str>) -> Result<bool> {
        let kinds = self.kinds.keys().filter(|n| name.is_none_or(|w| w == **n));
        let (mut taken, _) = self
            .take(cx, kinds.map(|name| (*name, 1)).collect(), 1)
            .await?;
        let Some(taken) = taken.pop() else {
            return Ok(false);
        };
        self.does(cx, taken, None).await.map(|()| true)
    }

    /// Does one that was taken: with no transaction and no connection held; how it went is written after it, and only if it is
    /// still the one taken.
    async fn does(
        &self,
        cx: &Context,
        taken: Taken,
        stops: Option<watch::Receiver<bool>>,
    ) -> Result<()> {
        let Some(kind) = self.kinds.get(taken.name) else {
            return Ok(());
        };
        let job = Job(Arc::new(Inner {
            cx: cx.clone(),
            id: taken.id,
            name: taken.name,
            cause: format!("{} after {}", taken.name, taken.cause),
            tries: taken.tries,
            so_far: taken.so_far.clone(),
            within: kind.within,
            ends: Mutex::new(Instant::now() + kind.within),
            stops,
        }));
        let done = if taken.silent > SILENT {
            Err(anyhow!("the program ended {SILENT} times on end while it did it").into())
        } else {
            // One that panics has failed, and takes nothing else with it.
            let doing =
                AssertUnwindSafe((kind.run)(taken.input.clone(), job.clone())).catch_unwind();
            tokio::select! {
                done = doing => done.unwrap_or_else(|_| Err(anyhow!("it panicked").into())),
                () = job.over() => Err(anyhow!("it took too long").into()),
            }
        };
        if let Err(Error::Failed(error)) = &done
            && error.is::<GivenBack>()
        {
            return self.give_back(cx, &taken, cx.now(), None).await;
        }
        if let Err(error) = &done
            && not_called(error)
        {
            let at = later(cx, nth(kind, &taken).unwrap_or(Duration::from_mins(1)));
            let why = Some(Why::of(error));
            return self.give_back(cx, &taken, at, why).await;
        }
        if let Err(error) = &done {
            tracing::warn!(%error, task = taken.name, id = taken.id, tries = taken.tries, "a task not done");
        }
        self.settle(cx, &taken, kind, done).await
    }

    /// Takes what is due, `most` at the most and of each kind so many as there is room for: the first of each kind, then the
    /// second of each, so that all have their turn. It is put off by as long as it may take, which is this instance's then (one
    /// that stops in the middle leaves it to another). Gives, too, when the next of these kinds is due.
    async fn take(
        &self,
        cx: &Context,
        room: Vec<(&'static str, usize)>,
        most: usize,
    ) -> Result<(Vec<Taken>, Option<Timestamp>)> {
        let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let names: Vec<&'static str> = room.iter().map(|(name, _)| *name).collect();
        let until = names.iter().map(|name| {
            let within = self.kinds.get(name).map(|kind| kind.within);
            until(cx, within.unwrap_or_default())
        });
        let mut ask = Batch::default();
        ask.read(
            "tasks",
            TAKE,
            vec![
                Box::new(names.clone()),
                Box::new(room.iter().map(|(_, n)| count(*n)).collect::<Vec<_>>()),
                Box::new(until.collect::<Vec<_>>()),
                Box::new(cx.now()),
                Box::new(count(most)),
            ],
        );
        ask.read("tasks", NEXT, vec![Box::new(names)]);
        let mut got = {
            let db = cx.write.get().await.map_err(roka_database::Error::from)?;
            ask.alone(&db).await?.into_iter().map(Got::rows)
        };
        let (rows, next) = (
            got.next().unwrap_or_default(),
            got.next().unwrap_or_default(),
        );
        let next = match next.first() {
            Some(row) => row.try_get(0)?,
            None => None,
        };
        let mut taken = Vec::with_capacity(rows.len());
        for row in &rows {
            let Some((name, _)) = self.kinds.get_key_value(row.try_get::<_, &str>(1)?) else {
                continue; // it was asked for by name
            };
            taken.push(Taken {
                id: row.try_get(0)?,
                name,
                input: row.try_get(2)?,
                cause: row.try_get(3)?,
                tries: row.try_get(4)?,
                so_far: row.try_get::<_, Option<Json>>(5)?.unwrap_or_default(),
                silent: row.try_get(6)?,
            });
        }
        Ok((taken, next))
    }

    /// For whoever has a place for it from `at` on; no try is used up. `why` it was put off, if it is not only another's turn.
    async fn give_back(
        &self,
        cx: &Context,
        taken: &Taken,
        at: Timestamp,
        why: Option<Why>,
    ) -> Result<()> {
        let (failed, away) = why.map(|why| (why.failed, why.away)).unzip();
        let mut back = Batch::default();
        back.change(
            "tasks",
            None,
            "UPDATE roka_tasks.task SET tries = tries - 1, at = coalesce(least($3, again), $3), again = NULL, doing = false, failed = coalesce($4, failed), away = CASE WHEN $4 IS NULL THEN away ELSE $6 END, since = CASE WHEN $4 IS NULL THEN since ELSE coalesce(since, $5) END, silent = 0 WHERE id = $1 AND tries = $2 AND NOT stopped",
            vec![
                Box::new(taken.id),
                Box::new(taken.tries),
                Box::new(at),
                Box::new(failed),
                Box::new(cx.now()),
                Box::new(away.flatten()),
            ],
        );
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        back.alone(&db).await?;
        cx.wake();
        Ok(())
    }

    /// Writes how it went. Whatever becomes of what it does when it is given up, it is given up: it would be tried again for ever.
    async fn settle(
        &self,
        cx: &Context,
        taken: &Taken,
        kind: &Kind,
        done: Result<()>,
    ) -> Result<()> {
        let error = match done {
            Ok(()) => {
                // Put in again while it was done, it may not have seen what that was for.
                let mine = || -> Vec<roka_database::Param> {
                    vec![Box::new(taken.id), Box::new(taken.tries)]
                };
                if self.write(cx, DONE, mine()).await? == 0
                    && self.write(cx, ANEW, mine()).await? > 0
                {
                    cx.woken.send_modify(|n| *n += 1);
                }
                return Ok(());
            }
            Err(error) => error,
        };
        let again = nth(kind, taken);
        if let Some(wait) = again.filter(|_| error.refusal().is_none() && taken.silent <= SILENT) {
            let sql = "UPDATE roka_tasks.task SET at = $3, again = NULL, doing = false, failed = $4, refusal = NULL, away = $6, since = coalesce(since, $5), silent = 0 WHERE id = $1 AND tries = $2 AND NOT stopped";
            return self
                .write(
                    cx,
                    sql,
                    vec![
                        Box::new(taken.id),
                        Box::new(taken.tries),
                        Box::new(later(cx, wait)),
                        Box::new(error.to_string()),
                        Box::new(cx.now()),
                        Box::new(away(&error).map(str::to_owned)),
                    ],
                )
                .await
                .map(drop);
        }
        // What was refused may be otherwise by now, where it was put in again meanwhile.
        let mine: Vec<roka_database::Param> = vec![Box::new(taken.id), Box::new(taken.tries)];
        if self.write(cx, ANEW, mine).await? > 0 {
            cx.woken.send_modify(|n| *n += 1);
            return Ok(());
        }
        let why = Why::of(&error);
        // What it does when it is given up may be what ended the program: the next to take it up leaves that out.
        if taken.silent > SILENT + 1 {
            return self.give_up(cx, taken, &why, None).await;
        }
        let Err(error) = self.give_up(cx, taken, &why, Some(kind)).await else {
            return Ok(());
        };
        tracing::error!(%error, task = taken.name, id = taken.id, "what it does when it is given up went wrong");
        let failed = format!(
            "{}; and then, what it does when it is given up: {error}",
            why.failed
        );
        self.give_up(cx, taken, &Why { failed, ..why }, None).await
    }

    /// Has it wait for a person, with what the kind does then.
    async fn give_up(
        &self,
        cx: &Context,
        taken: &Taken,
        why: &Why,
        kind: Option<&Kind>,
    ) -> Result<()> {
        let action = Action {
            outcome: Outcome::Failed,
            ..Action::new(taken.name)
        };
        let caller = Caller::system(format!("{} gave up", taken.name));
        cx.transaction(&caller, &action, |tx| {
            let (id, tries, why) = (taken.id, taken.tries, why.clone());
            let waits = kind.is_none_or(|kind| kind.waits);
            let gave_up = kind.map(|kind| (kind.gave_up)(taken.input.clone(), tx.clone()));
            async move {
                tx.note("task", id);
                tx.note("why", why.failed.as_str());
                let sql = "UPDATE roka_tasks.task SET stopped = true, doing = false, failed = $3, refusal = $4, away = $6, since = coalesce(since, $5), silent = 0 WHERE id = $1 AND tries = $2 AND NOT stopped";
                // Taken again by another meanwhile: that one writes how it went.
                let with: [&(dyn ToSql + Sync); 6] = [
                    &id,
                    &tries,
                    &why.failed,
                    &why.refusal,
                    &tx.now(),
                    &why.away,
                ];
                if tx.execute(sql, &with).await? == 1 {
                    if let Some(gave_up) = gave_up {
                        gave_up.await?;
                    }
                    if !waits {
                        tx.execute("DELETE FROM roka_tasks.task WHERE id = $1", &[&id])
                            .await?;
                    }
                }
                Ok(())
            }
        })
        .await
    }

    async fn write(
        &self,
        cx: &Context,
        sql: &'static str,
        with: Vec<roka_database::Param>,
    ) -> Result<u64> {
        let mut batch = Batch::default();
        batch.change("tasks", None, sql, with);
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let got = batch.alone(&db).await?.pop();
        Ok(match got {
            Some(Got::Changed(n)) => n,
            Some(Got::Rows(_)) | None => 0,
        })
    }

    /// The names of the tasks this program does.
    pub fn names(&self) -> Vec<&'static str> {
        self.kinds.keys().copied().collect()
    }

    /// What waits for a person, the oldest first.
    pub async fn stopped(&self, db: &Reader) -> Result<Vec<Stopped>> {
        let sql = format!(
            "SELECT id, name, input, CASE WHEN stopped THEN coalesce(failed, '') ELSE '{UNKNOWN}' END AS failed, CASE WHEN stopped THEN refusal END AS refusal, CASE WHEN stopped THEN away END AS away, at FROM roka_tasks.task WHERE {WAITS} ORDER BY id LIMIT 1000"
        );
        db.all(&sql, &[&self.names(), &(db.now() - NOBODY)]).await
    }

    /// What did not go well and is tried again by itself, what has gone wrong longest first.
    pub async fn failing(&self, db: &Reader) -> Result<Vec<Failing>> {
        let sql = "SELECT id, name, input, failed, away, since, tries, CASE WHEN NOT doing THEN at END AS next FROM roka_tasks.task WHERE failed IS NOT NULL AND NOT stopped AND name = ANY ($1) ORDER BY since, id LIMIT 1000";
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
        let gone = self.resolved(tx, "id", &id, again, why).await?;
        let Some(Resolved { name, .. }) = gone else {
            return Ok(false);
        };
        tx.note("task", id);
        tx.note("name", name);
        Ok(true)
    }

    /// The same for all of a kind: what the other side being down for a day left behind. Gives how many there were.
    pub async fn resolve_all(&self, tx: &Tx, name: &str, again: bool, why: &str) -> Result<i64> {
        let gone = self.resolved(tx, "name", &name, again, why).await?;
        let Some(Resolved { name, many }) = gone else {
            return Ok(0);
        };
        tx.note("tasks", many);
        tx.note("name", name);
        Ok(many)
    }

    /// The same for some of them, each of whatever kind: what one page shows as one. Gives how many were there still.
    pub async fn retry_these(&self, tx: &Tx, ids: &[i64], why: &str) -> Result<i64> {
        let (mut done, mut names) = (Vec::<i64>::new(), BTreeSet::<String>::new());
        for id in ids {
            if let Some(Resolved { name, .. }) = self.resolved(tx, "id", id, true, why).await? {
                done.push(*id);
                names.insert(name);
            }
        }
        // Those that were gone by then are not said to have been tried again.
        if !done.is_empty() {
            tx.note("tasks", done.as_slice());
            tx.note("names", Vec::from_iter(names));
        }
        Ok(i64::try_from(done.len())?)
    }

    async fn resolved(
        &self,
        tx: &Tx,
        by: &str,
        of: &(dyn ToSql + Sync),
        again: bool,
        why: &str,
    ) -> Result<Option<Resolved>> {
        let (does, which) = if again {
            (
                "UPDATE roka_tasks.task SET stopped = false, doing = false, tries = 0, silent = 0, at = $4",
                format!("{WAITS} OR (failed IS NOT NULL AND NOT doing AND at > $4)"),
            )
        } else {
            ("DELETE FROM roka_tasks.task", WAITS.to_owned())
        };
        let sql = format!(
            "WITH gone AS ({does} WHERE {by} = $3 AND ({which}) AND $4::timestamptz IS NOT NULL RETURNING name) SELECT name, count(*) AS many FROM gone GROUP BY name"
        );
        let now = tx.now();
        let gone = tx
            .maybe(&sql, &[&self.names(), &(now - NOBODY), of, &now])
            .await?;
        if gone.is_some() {
            tx.note("why", why);
            tx.wakes();
        }
        Ok(gone)
    }

    /// Looks how much there is to do, for the metrics, and gives what nobody takes up.
    pub async fn measure(&self, cx: &Context) -> Result<Vec<Late>> {
        let sql = "SELECT name, count(*) FILTER (WHERE NOT stopped AND at <= $1), coalesce(extract(epoch FROM $1 - min(at) FILTER (WHERE NOT stopped AND at <= $1)), 0)::float8, count(*) FILTER (WHERE stopped) FROM roka_tasks.task GROUP BY name";
        let mut lanes: BTreeMap<Lane, Waiting> = self
            .kinds
            .values()
            .map(|k| (k.lane, Waiting::default()))
            .collect();
        let rows = {
            let db = cx.write.get().await.map_err(roka_database::Error::from)?;
            roka_database::rows(&db, sql, &[&cx.now()]).await?
        };
        let mut late = Vec::new();
        let long = NOBODY.as_secs_f64();
        for row in rows {
            let name: &str = row.try_get(0)?;
            let (due, oldest, stopped): (i64, f64, i64) =
                (row.try_get(1)?, row.try_get(2)?, row.try_get(3)?);
            let Some(kind) = self.kinds.get(name) else {
                if oldest > long {
                    late.push(Late {
                        what: name.to_owned(),
                        due,
                        oldest,
                        why: UNKNOWN.into(),
                    });
                }
                continue;
            };
            let of = lanes.entry(kind.lane).or_default();
            of.due += due;
            of.oldest = of.oldest.max(oldest);
            of.stopped += stopped;
        }
        for (lane, waiting) in lanes {
            gauges().say(lane, &waiting);
            if waiting.oldest > long {
                late.push(Late {
                    what: lane.as_str().to_owned(),
                    due: waiting.due,
                    oldest: waiting.oldest,
                    why: "no instance has places for these tasks (APP_DOES), or too few".into(),
                });
            }
        }
        Ok(late)
    }
}

/// What waited for a person and does no more: of which kind, and how many.
#[derive(Record)]
struct Resolved {
    name: String,
    many: i64,
}

/// $1 to $3 are the kinds, how many of each, and until when one taken now is this instance's; $4 is now, $5 how many in all.
const TAKE: &str = "WITH due AS (
  SELECT t.id, t.at, k.until, row_number() OVER (PARTITION BY k.name ORDER BY t.at, t.id) AS nth
  FROM unnest($1::text[], $2::bigint[], $3::timestamptz[]) AS k(name, room, until)
  CROSS JOIN LATERAL (
    SELECT id, at FROM roka_tasks.task WHERE name = k.name AND NOT stopped AND at <= $4 ORDER BY at, id LIMIT k.room FOR UPDATE SKIP LOCKED
  ) t
), mine AS MATERIALIZED (SELECT id, until FROM due ORDER BY nth, at, id LIMIT $5)
UPDATE roka_tasks.task t SET tries = tries + 1, silent = silent + 1, at = mine.until, doing = true, again = NULL
FROM mine WHERE t.id = mine.id
RETURNING t.id, t.name, t.input, t.cause, t.tries, t.so_far, t.silent";
/// When the next of these kinds is due: the first of each, by the index.
const NEXT: &str = "SELECT min(t.at) FROM unnest($1::text[]) AS k(name) CROSS JOIN LATERAL (SELECT at FROM roka_tasks.task WHERE name = k.name AND NOT stopped ORDER BY at, id LIMIT 1) t";
const DONE: &str =
    "DELETE FROM roka_tasks.task WHERE id = $1 AND tries = $2 AND NOT stopped AND again IS NULL";
/// Put in again while it was done: it is as new.
const ANEW: &str = "UPDATE roka_tasks.task SET at = again, again = NULL, doing = false, tries = 0, silent = 0, failed = NULL, refusal = NULL, away = NULL, since = NULL, done = NULL, parts = NULL, so_far = NULL WHERE id = $1 AND tries = $2 AND NOT stopped AND again IS NOT NULL";

/// Which rows wait for a person: $1 are the kinds this program knows, $2 since when one it does not know has been due.
const WAITS: &str = "stopped OR (at <= $2 AND name <> ALL ($1))";

/// The input of a task. One this program cannot read may be of a newer one beside it, and is tried again like any other.
fn read<T: Task>(input: Json) -> Result<T> {
    Ok(serde_json::from_value(input).map_err(|e| anyhow!("its input cannot be read: {e}"))?)
}

/// How long to wait after this try before the next; none after the last.
fn nth(kind: &Kind, taken: &Taken) -> Option<Duration> {
    let nth = usize::try_from(taken.tries - 1).unwrap_or_default();
    kind.again.get(nth).copied()
}

/// In so long, and a little more at random, so that what failed together is not tried together.
fn later(cx: &Context, wait: Duration) -> Timestamp {
    let wait = SignedDuration::try_from(wait).unwrap_or(SignedDuration::from_hours(8));
    let most = i64::try_from(wait.as_millis() / 2).unwrap_or_default();
    cx.now() + wait + SignedDuration::from_millis(rand::random_range(0..=most))
}

/// Why one did not go well, as it is written down.
#[derive(Clone)]
struct Why {
    failed: String,
    refusal: Option<Json>,
    away: Option<String>,
}

impl Why {
    fn of(error: &Error) -> Self {
        let refusal = error.refusal().map(serde_json::to_value);
        Self {
            failed: error.to_string(),
            refusal: refusal.and_then(std::result::Result::ok),
            away: away(error).map(str::to_owned),
        }
    }
}

/// Puts in, with the commit it goes into, work that has gone wrong elsewhere already and waits for a person from the start: what
/// it does then is what is done when he has it tried again.
pub fn stopped<T: Task>(
    into: &mut Batch,
    task: &T,
    cause: &str,
    why: &Error,
    now: Timestamp,
) -> Result<()> {
    let why = Why::of(why);
    into.change(
        format!("task {}", T::NAME),
        Some(1),
        "INSERT INTO roka_tasks.task (name, input, cause, at, failed, refusal, away, since, stopped) VALUES ($1, $2, $3, $4, $5, $6, $7, $4, true)",
        vec![
            Box::new(T::NAME),
            Box::new(serde_json::to_value(task)?),
            Box::new(cause.to_owned()),
            Box::new(now),
            Box::new(why.failed),
            Box::new(why.refusal),
            Box::new(why.away),
        ],
    );
    Ok(())
}

struct Gauges {
    due: Gauge<i64>,
    oldest: Gauge<f64>,
    stopped: Gauge<i64>,
}

fn gauges() -> &'static Gauges {
    static GAUGES: std::sync::LazyLock<Gauges> = std::sync::LazyLock::new(|| {
        let meter = global::meter("app");
        let count = |name: &'static str, what: &'static str| {
            meter.i64_gauge(name).with_description(what).build()
        };
        Gauges {
            due: count("app.tasks.due", "tasks due and not taken yet"),
            oldest: meter
                .f64_gauge("app.tasks.oldest_due_age")
                .with_unit("s")
                .with_description("how long the oldest task due has waited")
                .build(),
            stopped: count("app.tasks.stopped", "tasks that wait for a person"),
        }
    });
    &GAUGES
}

impl Gauges {
    fn say(&self, lane: Lane, waiting: &Waiting) {
        let lane = [KeyValue::new("lane", lane.as_str())];
        self.due.record(waiting.due, &lane);
        self.oldest.record(waiting.oldest, &lane);
        self.stopped.record(waiting.stopped, &lane);
    }
}
