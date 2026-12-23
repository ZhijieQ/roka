use std::{
    collections::{BTreeMap, HashMap},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use anyhow::anyhow;
use futures_util::{FutureExt, future::BoxFuture};
use jiff::{SignedDuration, Timestamp};
use opentelemetry::{KeyValue, global, metrics::Histogram};
use roka_core::{Action, AtWork, Caller, Context, Error, Outcome, Result, Tx};
use roka_database::Mode;
use roka_database::{Batch, Got};
use serde_json::Value as Json;
use tokio::{sync::watch, task::JoinSet, time::Instant};
use tokio_postgres::types::ToSql;

use crate::{
    About, Job, Lane, Pace, Task,
    batch::{DROP_CANCELLED, got_on},
    job::{ANEW, DONE, GivenBack, Inner, away, not_called, until},
    kinds::{LOCK, NEXT, TAKE},
};

/// What is known of a kind of work.
pub(crate) struct Kind {
    pub(crate) lane: Lane,
    at_once: usize,
    within: Duration,
    again: &'static [Duration],
    waits: bool,
    in_all: Option<usize>,
    pace: Option<Pace>,
    run: Box<dyn Fn(Json, Job) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    gave_up: Box<dyn Fn(Json, Tx) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    pub(crate) about: fn(Json) -> Option<About>,
}

/// All kinds of work there are, by name.
#[derive(Default)]
pub struct Queue {
    pub(crate) kinds: BTreeMap<&'static str, Kind>,
}

/// It is looked again after so long whatever was heard: a word may be lost, and an instance may end with what it took.
const LOOKED: Duration = Duration::from_secs(5);
/// What is due and another instance is about to take, or somebody puts in again: it is looked again at once, but not without a rest.
const REST: Duration = Duration::from_millis(100);
/// Taken up so often on end without a word of how it went, it is what ends the program: it is not taken up again.
const SILENT: i64 = 3;
/// One taken to be done now, as it stood when it was taken.
struct Taken {
    id: i64,
    run: uuid::Uuid,
    name: &'static str,
    input: Json,
    cause: String,
    so_far: Json,
    tries: i64,
    /// Taken up so often since a word of it last came back, this time too.
    silent: i64,
    /// What stands in [`Inner::asked`].
    asked: Vec<String>,
    batch: Option<uuid::Uuid>,
    follows: Option<uuid::Uuid>,
    /// Its batch was cancelled after somebody had taken it up who did not end it.
    cancelled: bool,
}

/// How one that was taken up went, as it is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Went {
    Done,
    Again,
    GaveUp,
    /// To be done by whoever has a place for it, or when another system is there again: it was no try.
    PutOff,
    /// Its batch was cancelled.
    Dropped,
}

impl Went {
    fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Again => "again",
            Self::GaveUp => "gave_up",
            Self::PutOff => "put_off",
            Self::Dropped => "dropped",
        }
    }
}

impl Queue {
    pub fn add<T: Task>(&mut self) -> Result<(), String> {
        let kind = Kind {
            lane: T::LANE,
            at_once: T::AT_ONCE,
            within: T::WITHIN,
            again: T::AGAIN,
            waits: T::WAITS,
            in_all: T::IN_ALL,
            pace: T::PACE,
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
        while self.one(cx).await? {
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
        let mut lanes = JoinSet::new();
        for &(lane, places) in most {
            let (this, cx, stop) = (self.clone(), cx.clone(), stop.clone());
            lanes.spawn(async move { this.lane(&cx, lane, places, stop).await });
        }
        while let Some(ended) = lanes.join_next().await {
            if let Err(error) = ended {
                // One lane alone would be missing until the program is begun anew: whoever runs this sees that it ended.
                tracing::error!(%error, "tasks");
                return;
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
    async fn one(&self, cx: &Context) -> Result<bool> {
        let kinds = self.kinds.keys();
        let (mut taken, _) = self
            .take(cx, kinds.map(|name| (*name, 1)).collect(), 1)
            .await?;
        let Some(taken) = taken.pop() else {
            return Ok(false);
        };
        self.does(cx, taken, None).await.map(|()| true)
    }

    /// Does one that was taken, counts it, and sees to what waits for its end.
    async fn does(
        &self,
        cx: &Context,
        taken: Taken,
        stops: Option<watch::Receiver<bool>>,
    ) -> Result<()> {
        let Some(kind) = self.kinds.get(taken.name) else {
            return Ok(());
        };
        let begun = Instant::now();
        let went = self.goes(cx, &taken, kind, stops).await?;
        let labels = [
            KeyValue::new("task", taken.name),
            KeyValue::new("outcome", went.as_str()),
        ];
        TOOK.record(begun.elapsed().as_secs_f64(), &labels);
        // There is a place for one more of it, maybe on another instance.
        if kind.in_all.is_some() {
            cx.wake();
        }
        match taken.batch {
            Some(batch) if !matches!(went, Went::Again | Went::PutOff) => got_on(cx, batch).await,
            _ => Ok(()),
        }
    }

    /// Does it with no transaction and no connection held; how it went is written after it, and only if it is still the one taken.
    async fn goes(
        &self,
        cx: &Context,
        taken: &Taken,
        kind: &Kind,
        stops: Option<watch::Receiver<bool>>,
    ) -> Result<Went> {
        if taken.cancelled && self.dropped(cx, taken).await? {
            return Ok(Went::Dropped);
        }
        let job = Job(Arc::new(Inner {
            work: AtWork::new(
                cx,
                taken.name,
                format!("{} after {}", taken.name, taken.cause),
            ),
            id: taken.id,
            run: taken.run,
            tries: taken.tries,
            so_far: taken.so_far.clone(),
            within: kind.within,
            ends: Mutex::new(Instant::now() + kind.within),
            asked: Mutex::new(taken.asked.clone()),
            stops,
            batch: taken.batch,
            follows: taken.follows,
            finished: AtomicBool::new(false),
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
        if job.is_finished() {
            if let Err(error) = &done {
                tracing::error!(%error, task = taken.name, id = taken.id, "it went wrong after it was finished");
            }
            return Ok(Went::Done);
        }
        if done.is_err() && self.dropped(cx, taken).await? {
            return Ok(Went::Dropped);
        }
        if let Err(Error::Failed(error)) = &done
            && error.is::<GivenBack>()
        {
            return self.give_back(cx, taken, cx.now(), None).await;
        }
        if let Err(error) = &done
            && not_called(error)
        {
            let at = later(cx, nth(kind, taken).unwrap_or(Duration::from_mins(1)));
            let why = Some(Why::of(error));
            return self.give_back(cx, taken, at, why).await;
        }
        if let Err(error) = &done {
            tracing::warn!(%error, task = taken.name, id = taken.id, tries = taken.tries, "a task not done");
        }
        self.settle(cx, taken, kind, done).await
    }

    /// Takes it away where its batch was cancelled meanwhile.
    async fn dropped(&self, cx: &Context, taken: &Taken) -> Result<bool> {
        if taken.batch.is_none() {
            return Ok(false);
        }
        let mine: Vec<roka_database::Param> = vec![Box::new(taken.id), Box::new(taken.tries)];
        Ok(self.write(cx, DROP_CANCELLED, mine).await? > 0)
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
        let of = |name: &&'static str| self.kinds.get(*name);
        let in_all = names
            .iter()
            .map(|name| of(name).and_then(|kind| kind.in_all).map(count));
        let in_all: Vec<Option<i64>> = in_all.collect();
        let paces = names
            .iter()
            .map(|name| of(name).and_then(|kind| kind.pace).map(Pace::apart));
        let (apart, burst): (Vec<_>, Vec<_>) = paces.map(Option::unzip).unzip();
        let limited: Vec<&'static str> = std::iter::zip(&names, std::iter::zip(&in_all, &apart))
            .filter(|(_, (in_all, apart))| in_all.is_some() || apart.is_some())
            .map(|(name, _)| *name)
            .collect();
        let alone = limited.is_empty();
        let mut ask = Batch::default();
        if !alone {
            ask.read("tasks", LOCK, vec![Box::new(limited), Box::new(cx.now())]);
        }
        ask.read(
            "tasks",
            TAKE,
            vec![
                Box::new(names.clone()),
                Box::new(room.iter().map(|(_, n)| count(*n)).collect::<Vec<_>>()),
                Box::new(until.collect::<Vec<_>>()),
                Box::new(in_all.clone()),
                Box::new(apart),
                Box::new(burst),
                Box::new(cx.now()),
                Box::new(count(most)),
            ],
        );
        ask.read(
            "tasks",
            NEXT,
            vec![Box::new(names), Box::new(in_all), Box::new(cx.now())],
        );
        let mut got = if alone {
            let db = cx.write.get().await?;
            ask.alone(&db).await?
        } else {
            let tx = roka_database::Tx::begin(&cx.write, Mode::Write).await?;
            tx.commit(ask).await?
        };
        let next = got.pop().map(Got::rows).unwrap_or_default();
        let rows = got.pop().map(Got::rows).unwrap_or_default();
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
                run: row.try_get(7)?,
                asked: row.try_get(8)?,
                batch: row.try_get(9)?,
                follows: row.try_get(10)?,
                cancelled: row.try_get(11)?,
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
    ) -> Result<Went> {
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
        let db = cx.write.get().await?;
        back.alone(&db).await?;
        cx.wake();
        Ok(Went::PutOff)
    }

    /// Writes how it went. Whatever becomes of what it does when it is given up, it is given up: it would be tried again for ever.
    async fn settle(
        &self,
        cx: &Context,
        taken: &Taken,
        kind: &Kind,
        done: Result<()>,
    ) -> Result<Went> {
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
                return Ok(Went::Done);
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
                        Box::new(kept(&error.to_string())),
                        Box::new(cx.now()),
                        Box::new(away(&error).map(str::to_owned)),
                    ],
                )
                .await
                .map(|_| Went::Again);
        }
        // What was refused may be otherwise by now, where it was put in again meanwhile.
        let mine: Vec<roka_database::Param> = vec![Box::new(taken.id), Box::new(taken.tries)];
        if self.write(cx, ANEW, mine).await? > 0 {
            cx.woken.send_modify(|n| *n += 1);
            return Ok(Went::Again);
        }
        let why = Why::of(&error);
        // What it does when it is given up may be what ended the program: the next to take it up leaves that out.
        if taken.silent > SILENT + 1 {
            self.give_up(cx, taken, &why, None).await?;
            return Ok(Went::GaveUp);
        }
        let Err(error) = self.give_up(cx, taken, &why, Some(kind)).await else {
            return Ok(Went::GaveUp);
        };
        tracing::error!(%error, task = taken.name, id = taken.id, "what it does when it is given up went wrong");
        let failed = format!(
            "{}; and then, what it does when it is given up: {error}",
            why.failed
        );
        self.give_up(cx, taken, &Why { failed, ..why }, None)
            .await?;
        Ok(Went::GaveUp)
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
            let batch = taken.batch;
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
                        if let Some(batch) = batch {
                            let sql = "UPDATE roka_tasks.batch SET dropped = dropped + 1 WHERE id = $1";
                            tx.execute(sql, &[&batch]).await?;
                        }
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
        let db = cx.write.get().await?;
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
}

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

/// What went wrong, as the database can keep it: another system may have said anything, and as much as it likes.
fn kept(said: &str) -> String {
    said.chars().filter(|c| *c != '\0').take(LONGEST).collect()
}
const LONGEST: usize = 2000;

impl Why {
    fn of(error: &Error) -> Self {
        let refusal = error.refusal().map(serde_json::to_value);
        Self {
            failed: kept(&error.to_string()),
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

static TOOK: std::sync::LazyLock<Histogram<f64>> = std::sync::LazyLock::new(|| {
    global::meter("app")
        .f64_histogram("app.tasks.duration")
        .with_unit("s")
        .with_description("how long a task took, by which it is and how it went")
        .build()
});
