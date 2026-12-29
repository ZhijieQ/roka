use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use anyhow::anyhow;
use futures_util::{FutureExt, future::BoxFuture};
use jiff::{SignedDuration, Timestamp};
use opentelemetry::{KeyValue, global, metrics::Histogram};
use roka_core::{Action, AtWork, Caller, Context, Error, Outcome, Result, TaskDue, Topic, Tx};
use roka_database::Mode;
use roka_database::{Batch, Got};
use roka_telemetry::Place;
use serde_json::Value as Json;
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::Instant,
};
use tokio_postgres::types::ToSql;
use tracing::{Instrument, Span, field::Empty};

use crate::{
    About, Job, LONG, Lane, Pace, Task, UNWELL,
    batch::{DROP_CANCELLED, got_on},
    job::{ANEW, GivenBack, Inner, away, not_called, until},
    kinds::{LOCK, NEXT, TAKE},
    places::{Counts, Places},
};

/// What is known of a kind of work.
pub(crate) struct Kind {
    pub(crate) lane: Lane,
    pub(crate) at_once: usize,
    within: Duration,
    again: &'static [Duration],
    waits: bool,
    in_all: Option<usize>,
    pace: Option<Pace>,
    run: Box<dyn Fn(Json, Job) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    gave_up: Box<dyn Fn(Json, Tx) -> BoxFuture<'static, Result<()>> + Send + Sync>,
    pub(crate) about: fn(Json) -> Option<About>,
}

impl Kind {
    /// There may only be so many of it over all instances, or so many begun in a while.
    fn is_limited(&self) -> bool {
        self.in_all.is_some() || self.pace.is_some()
    }
}

/// All kinds of work there are, by name.
#[derive(Default)]
pub struct Queue {
    pub(crate) kinds: BTreeMap<&'static str, Kind>,
    pub(crate) doing: Counts,
}

/// Whatever was heard, it is looked again so long after the last time: a word may be lost, and an instance may end with what it took.
const LOOKED: Duration = Duration::from_secs(5);
/// What is due and another instance is about to take, or somebody puts in again: it is looked again at once, but not without a rest.
const REST: Duration = Duration::from_millis(100);
/// Taken up so often on end without a word of how it went, it is what ends the program: it is not taken up again.
const SILENT: i64 = 3;
/// Those done of which it is not written down yet are written down together: more than so many wait for the next time.
const TOGETHER: usize = 500;

/// Of what kinds something is looked for: how many of each there are places for, in which lane, and since when it may be due.
struct Looked {
    name: &'static str,
    room: usize,
    lane: Lane,
    places: usize,
    from: Timestamp,
}

/// What one look gave.
#[derive(Default)]
struct Found {
    taken: Vec<Taken>,
    /// Since when the first there is of a kind has been due, or when it will be; and when it may begin.
    first: HashMap<String, (Timestamp, Option<Timestamp>)>,
}

/// One that was done, and stands in the database as under way.
struct Over {
    id: i64,
    hold: uuid::Uuid,
    name: &'static str,
    batch: Option<uuid::Uuid>,
    /// It was among what has not gone well for long.
    unwell: bool,
}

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
    turn: i64,
    /// Its batch was cancelled after somebody had taken it up who did not end it.
    cancelled: bool,
    /// Whose it is: another each time it is taken up.
    hold: uuid::Uuid,
    /// Since when it has not gone well.
    since: Option<Timestamp>,
    trace: Option<Place>,
}

impl Taken {
    /// It is among what has not gone well for long, and is told to be when it is so no more.
    fn is_unwell(&self, cx: &Context) -> bool {
        self.since.is_some_and(|since| since <= cx.now() - LONG)
    }

    fn span(&self) -> Span {
        let batch = self.batch.map(tracing::field::display);
        let span = tracing::info_span!(parent: None, "task", otel.name = format!("task {}", self.name), otel.kind = "consumer", app.task.name = self.name, app.task.id = self.id, app.task.tries = self.tries, app.task.batch = batch, app.task.outcome = Empty, otel.status_code = Empty);
        let from = self.trace.map(|from| match self.tries {
            1 => from,
            _ => from.apart(),
        });
        if let Some(from) = from {
            from.goes_on_in(&span);
        }
        span
    }
}

/// How one that was taken up went, as it is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Went {
    /// And written down with the last it did ([`Job::finish`]).
    Done,
    /// It is still to be crossed off.
    Over,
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
            Self::Done | Self::Over => "done",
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

    /// Does what is due in each lane, as many at once as there are places for, until `stop` says so, and finishes what it took up. The
    /// places may change at any time; a lane that has none is left to other instances.
    ///
    /// It takes as much of what is due as it has places for, of all lanes in one statement, and looks again when a place is free, when
    /// something was put in, and when the next is due. Of each kind it knows since when the first is due, and looks at nothing before:
    /// there lies what was done and is not cleared away yet, which may be millions. What is put in says from when it is due; for what
    /// was not heard, it looks beside it every few seconds at what has come since the last look.
    pub async fn run(
        self: &Arc<Self>,
        cx: &Context,
        places: &watch::Receiver<Places>,
        stop: &watch::Receiver<bool>,
    ) {
        let (mut stop, mut given) = (stop.clone(), places.clone());
        let due = cx.due.listen();
        let lanes: BTreeSet<Lane> = self.kinds.values().map(|kind| kind.lane).collect();
        let (over, ends) = mpsc::unbounded_channel();
        let crosses_off = tokio::spawn({
            let (this, cx) = (self.clone(), cx.clone());
            async move { this.cross_off(&cx, ends).await }
        });
        let mut under_way = JoinSet::new();
        let mut from = HashMap::<&'static str, Timestamp>::new();
        let mut looks = JoinSet::new();
        let mut look_at = Instant::now();
        while !*stop.borrow_and_update() {
            // What is told from here on is taken up the next time round: it was committed after what is read now.
            match due.told() {
                Some(TaskDue::From(at)) => {
                    from.values_mut().for_each(|from| *from = at.min(*from));
                }
                Some(TaskDue::Anything) => look_at = Instant::now(),
                None => {}
            }
            if looks.is_empty() && look_at <= Instant::now() {
                let (this, cx) = (self.clone(), cx.clone());
                looks.spawn(async move { this.look(&cx).await });
            }
            let now = cx.now();
            let mut asked = Vec::new();
            let (has, doing) = (given.borrow_and_update().clone(), self.doing_here());
            for &lane in &lanes {
                let of = |name: &str| doing.get(name).copied().unwrap_or_default();
                let kinds = || self.kinds.iter().filter(|(_, kind)| kind.lane == lane);
                let free = has.in_lane(lane);
                let free = free.saturating_sub(kinds().map(|(name, _)| of(name)).sum());
                for (name, kind) in kinds() {
                    let room = has.for_kind(name, kind).saturating_sub(of(name)).min(free);
                    let from = *from.entry(*name).or_insert(now);
                    if room > 0 {
                        asked.push(Looked {
                            name,
                            room,
                            lane,
                            places: free,
                            from,
                        });
                    }
                }
            }
            let mut wait = LOOKED;
            match self.take(cx, &asked).await {
                Ok(found) => {
                    let count = |lane| {
                        found
                            .taken
                            .iter()
                            .filter(|one| self.lane_of(one) == Some(lane))
                            .count()
                    };
                    let full: HashSet<Lane> = asked
                        .iter()
                        .filter(|one| count(one.lane) >= one.places)
                        .map(|one| one.lane)
                        .collect();
                    for one in &asked {
                        let first = found.first.get(one.name);
                        from.insert(one.name, first.map_or(now, |(at, _)| now.min(*at)));
                        let taken = found.taken.iter().filter(|t| t.name == one.name).count();
                        if let Some((_, Some(next))) = first
                            && taken < one.room
                            && !full.contains(&one.lane)
                        {
                            let until = Duration::try_from(*next - cx.now()).unwrap_or_default();
                            wait = wait.min(until.clamp(REST, LOOKED));
                        }
                    }
                    for one in found.taken {
                        let (this, cx, stop) = (self.clone(), cx.clone(), stop.clone());
                        let (name, over) = (one.name, over.clone());
                        let counted = self.doing.one_of(name);
                        under_way.spawn(async move {
                            let _counted = counted;
                            if let Err(error) = this.does(&cx, one, Some(stop), Some(&over)).await {
                                // It is taken up again when it is no longer this instance's.
                                tracing::error!(%error, task = name, "how a task went is not written down");
                            }
                        });
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "tasks");
                    wait = Duration::from_secs(1);
                }
            }
            tokio::select! {
                _ = stop.changed() => {}
                Ok(()) = given.changed() => {}
                told = due.next() => match told {
                    TaskDue::From(at) => from.values_mut().for_each(|from| *from = at.min(*from)),
                    TaskDue::Anything => look_at = Instant::now(),
                },
                Some(_) = under_way.join_next() => while under_way.try_join_next().is_some() {},
                Some(seen) = looks.join_next() => {
                    look_at = Instant::now() + LOOKED;
                    match seen.map_err(|error| Error::from(anyhow!(error))).flatten() {
                        Ok(first) => for (name, from) in &mut from {
                            if let Some(Some(at)) = first.get(*name) {
                                *from = (*at).min(*from);
                            }
                        },
                        Err(error) => tracing::error!(%error, "looking through the tasks"),
                    }
                }
                () = tokio::time::sleep(wait) => {}
                () = tokio::time::sleep_until(look_at), if looks.is_empty() => {}
            }
        }
        while under_way.join_next().await.is_some() {}
        drop(over);
        if let Err(error) = crosses_off.await {
            tracing::error!(%error, "how tasks went is not written down");
        }
    }

    fn lane_of(&self, taken: &Taken) -> Option<Lane> {
        self.kinds.get(taken.name).map(|kind| kind.lane)
    }

    /// Crosses off what was done: all that came while the last were written down together, so that the disk is waited for once.
    async fn cross_off(&self, cx: &Context, mut ends: mpsc::UnboundedReceiver<Over>) {
        let mut all = Vec::new();
        while ends.recv_many(&mut all, TOGETHER).await > 0 {
            if let Err(error) = self.crossed_off(cx, &all).await {
                // Those not crossed off are taken up again when they are no longer this instance's; batches are looked after every minute.
                tracing::error!(%error, tasks = all.len(), "what follows from tasks that were done");
            }
            all.clear();
        }
    }

    async fn crossed_off(&self, cx: &Context, all: &[Over]) -> Result<()> {
        let (ids, holds): (Vec<i64>, Vec<uuid::Uuid>) =
            all.iter().map(|one| (one.id, one.hold)).unzip();
        let sql = "DELETE FROM roka_tasks.task WHERE id = ANY ($1::bigint[]) AND hold = ($2::uuid[])[array_position($1, id)] AND NOT stopped AND again IS NULL";
        let mut batch = Batch::default();
        let limited = |one: &Over| self.kinds.get(one.name).is_some_and(Kind::is_limited);
        if !all.iter().any(limited) {
            // Where the database ends and forgets it, they are done again, as when the program had ended.
            batch.say("SET LOCAL synchronous_commit = off");
        }
        batch.change("tasks", None, sql, vec![Box::new(ids), Box::new(holds)]);
        let tx = roka_database::Tx::begin(&cx.write, Mode::ByIndex).await?;
        let gone = match tx.commit(batch).await?.pop() {
            Some(Got::Changed(n)) => n,
            Some(Got::Rows(_)) | None => 0,
        };
        if usize::try_from(gone).is_ok_and(|gone| gone < all.len()) {
            // Put in again while it was done, it may not have seen what that was for. The rest are another's by now.
            for one in all {
                self.anew(cx, one.id, one.hold).await?;
            }
        }
        if all.iter().any(|one| one.unwell) {
            cx.events.tell([Topic::new(UNWELL)]);
        }
        let names: Vec<_> = all.iter().map(|one| one.name).collect();
        let batches: HashSet<_> = all.iter().filter_map(|one| one.batch).collect();
        self.ended(cx, &names, batches).await
    }

    /// Whether it was put in again meanwhile, and is as new.
    async fn anew(&self, cx: &Context, id: i64, hold: uuid::Uuid) -> Result<bool> {
        let rows = {
            let db = cx.write.get().await?;
            roka_database::rows(&db, ANEW, &[&id, &hold]).await?
        };
        let Some(row) = rows.first() else {
            return Ok(false);
        };
        cx.wake_from(row.try_get(0)?);
        Ok(true)
    }

    /// Does one of what is due, of any lane.
    async fn one(&self, cx: &Context) -> Result<bool> {
        let first = self.look(cx).await?;
        let kinds = self.kinds.keys().filter_map(|name| {
            Some(Looked {
                name,
                room: 1,
                lane: Lane::Io,
                places: 1,
                from: (*first.get(*name)?)?,
            })
        });
        let Some(taken) = self.take(cx, &kinds.collect::<Vec<_>>()).await?.taken.pop() else {
            return Ok(false);
        };
        self.does(cx, taken, None, None).await.map(|()| true)
    }

    /// Does one that was taken, counts it, and sees to what waits for its end.
    async fn does(
        &self,
        cx: &Context,
        taken: Taken,
        stops: Option<watch::Receiver<bool>>,
        over: Option<&mpsc::UnboundedSender<Over>>,
    ) -> Result<()> {
        let Some(kind) = self.kinds.get(taken.name) else {
            return Ok(());
        };
        let begun = Instant::now();
        let span = taken.span();
        let going = self.goes(cx, &taken, kind, stops);
        let going = roka_core::outside::as_of(taken.turn, going);
        let went = going.instrument(span.clone()).await?;
        let (outcome, took) = (went.as_str(), begun.elapsed().as_secs_f64());
        span.record("app.task.outcome", outcome);
        if matches!(went, Went::Again | Went::GaveUp) {
            span.record("otel.status_code", "ERROR");
        }
        span.in_scope(|| {
            let ms = (took * 1e6).round() / 1000.0;
            let (task, id, tries) = (taken.name, taken.id, taken.tries);
            tracing::info!(task, id, tries, outcome, ms, "task");
        });
        let labels = [
            KeyValue::new("task", taken.name),
            KeyValue::new("outcome", outcome),
        ];
        TOOK.record(took, &labels);
        if went == Went::Over {
            let one = Over {
                id: taken.id,
                hold: taken.hold,
                name: taken.name,
                batch: taken.batch,
                unwell: taken.is_unwell(cx),
            };
            let Some(over) = over else {
                return self.crossed_off(cx, &[one]).await;
            };
            return Ok(over
                .send(one)
                .map_err(|_| anyhow!("nobody crosses it off any more"))?);
        }
        let tried_again = matches!(went, Went::Again | Went::PutOff);
        if went == Went::GaveUp || !tried_again && taken.is_unwell(cx) {
            cx.events.tell([Topic::new(UNWELL)]);
        }
        let batch = taken.batch.filter(|_| !tried_again);
        self.ended(cx, &[taken.name], batch).await
    }

    /// There may be a place for one more of a kind of which there may be so many, on another instance too; and a batch got on.
    async fn ended(
        &self,
        cx: &Context,
        names: &[&'static str],
        batches: impl IntoIterator<Item = uuid::Uuid>,
    ) -> Result<()> {
        let limited = |name: &&str| {
            self.kinds
                .get(*name)
                .is_some_and(|kind| kind.in_all.is_some())
        };
        if names.iter().any(limited) {
            cx.wake_from(cx.now());
        }
        for batch in batches {
            got_on(cx, batch).await?;
        }
        Ok(())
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
            hold: taken.hold,
            limited: kind.is_limited(),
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
        let mine: Vec<roka_database::Param> = vec![Box::new(taken.id), Box::new(taken.hold)];
        Ok(self.write(cx, DROP_CANCELLED, mine).await? > 0)
    }

    /// Takes what is due, of each lane as much as it has places and of each kind so many as there is room for: the first of each kind,
    /// then the second of each, so that all have their turn. Each is this instance's for as long as it may take (one that stops in the
    /// middle leaves it to another). Gives, too, when the next of these kinds is due.
    async fn take(&self, cx: &Context, asked: &[Looked]) -> Result<Found> {
        if asked.is_empty() {
            return Ok(Found::default());
        }
        let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let names: Vec<&'static str> = asked.iter().map(|one| one.name).collect();
        let from: Vec<Timestamp> = asked.iter().map(|one| one.from).collect();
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
        let limited: (Vec<&'static str>, Vec<Timestamp>) =
            std::iter::zip(asked, std::iter::zip(&in_all, &apart))
                .filter(|(_, (in_all, apart))| in_all.is_some() || apart.is_some())
                .map(|(one, _)| (one.name, one.from))
                .unzip();
        let mut ask = Batch::default();
        if !limited.0.is_empty() {
            ask.read(
                "tasks",
                LOCK,
                vec![Box::new(limited.0), Box::new(cx.now()), Box::new(limited.1)],
            );
        }
        ask.read(
            "tasks",
            TAKE,
            vec![
                Box::new(names.clone()),
                Box::new(asked.iter().map(|one| count(one.room)).collect::<Vec<_>>()),
                Box::new(until.collect::<Vec<_>>()),
                Box::new(in_all.clone()),
                Box::new(apart),
                Box::new(burst),
                Box::new(cx.now()),
                Box::new(
                    asked
                        .iter()
                        .map(|one| one.lane.as_str())
                        .collect::<Vec<_>>(),
                ),
                Box::new(
                    asked
                        .iter()
                        .map(|one| count(one.places))
                        .collect::<Vec<_>>(),
                ),
                Box::new(from.clone()),
            ],
        );
        ask.read(
            "tasks",
            NEXT,
            vec![
                Box::new(names),
                Box::new(in_all),
                Box::new(cx.now()),
                Box::new(from),
            ],
        );
        let tx = roka_database::Tx::begin(&cx.write, Mode::ByIndex).await?;
        let mut got = tx.commit(ask).await?;
        let next = got.pop().map(Got::rows).unwrap_or_default();
        let rows = got.pop().map(Got::rows).unwrap_or_default();
        let mut first = HashMap::with_capacity(next.len());
        for row in &next {
            first.insert(row.try_get(0)?, (row.try_get(1)?, row.try_get(2)?));
        }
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
                turn: row.try_get(11)?,
                cancelled: row.try_get(12)?,
                hold: row.try_get(13)?,
                since: row.try_get(14)?,
                trace: row.try_get::<_, Option<&[u8]>>(15)?.and_then(Place::read),
            });
        }
        Ok(Found { taken, first })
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
        back.read(
            "tasks",
            "UPDATE roka_tasks.task SET tries = tries - 1, at = coalesce(least($3, again), $3), again = NULL, until = NULL, failed = coalesce($4, failed), away = CASE WHEN $4 IS NULL THEN away ELSE $6 END, since = CASE WHEN $4 IS NULL THEN since ELSE coalesce(since, $5) END, silent = 0 WHERE id = $1 AND hold = $2 AND NOT stopped RETURNING at",
            vec![
                Box::new(taken.id),
                Box::new(taken.hold),
                Box::new(at),
                Box::new(failed),
                Box::new(cx.now()),
                Box::new(away.flatten()),
            ],
        );
        let db = cx.write.get().await?;
        let got = back.alone(&db).await?.pop().map(Got::rows);
        if let Some(row) = got.unwrap_or_default().first() {
            cx.wake_from(row.try_get(0)?);
        }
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
            Ok(()) => return Ok(Went::Over),
            Err(error) => error,
        };
        let again = nth(kind, taken);
        if let Some(wait) = again.filter(|_| error.refusal().is_none() && taken.silent <= SILENT) {
            let sql = "UPDATE roka_tasks.task SET at = $3, again = NULL, until = NULL, failed = $4, refusal = NULL, away = $6, since = coalesce(since, $5), silent = 0 WHERE id = $1 AND hold = $2 AND NOT stopped";
            return self
                .write(
                    cx,
                    sql,
                    vec![
                        Box::new(taken.id),
                        Box::new(taken.hold),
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
        if self.anew(cx, taken.id, taken.hold).await? {
            if taken.is_unwell(cx) {
                cx.events.tell([Topic::new(UNWELL)]);
            }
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
            let (id, hold, why) = (taken.id, taken.hold, why.clone());
            let batch = taken.batch;
            let waits = kind.is_none_or(|kind| kind.waits);
            let gave_up = kind.map(|kind| (kind.gave_up)(taken.input.clone(), tx.clone()));
            async move {
                tx.note("task", id);
                tx.note("why", why.failed.as_str());
                let sql = "UPDATE roka_tasks.task SET stopped = true, until = NULL, failed = $3, refusal = $4, away = $6, since = coalesce(since, $5), silent = 0 WHERE id = $1 AND hold = $2 AND NOT stopped";
                // Taken again by another meanwhile: that one writes how it went.
                let with: [&(dyn ToSql + Sync); 6] = [
                    &id,
                    &hold,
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
        let tx = roka_database::Tx::begin(&cx.write, Mode::ByIndex).await?;
        Ok(match tx.commit(batch).await?.pop() {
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
/// it does then is what is done when he has it tried again. Once that is committed, [`Waits::told`].
pub fn stopped<T: Task>(
    into: &mut Batch,
    task: &T,
    cause: &str,
    why: &Error,
    now: Timestamp,
    turn: Option<i64>,
) -> Result<Waits> {
    let why = Why::of(why);
    into.change(
        format!("task {}", T::NAME),
        Some(1),
        "INSERT INTO roka_tasks.task (name, input, cause, at, failed, refusal, away, since, stopped, turn) VALUES ($1, $2, $3, $4, $5, $6, $7, $4, true, coalesce($8::bigint, roka.outside_turn()))",
        vec![
            Box::new(T::NAME),
            Box::new(serde_json::to_value(task)?),
            Box::new(cause.to_owned()),
            Box::new(now),
            Box::new(why.failed),
            Box::new(why.refusal),
            Box::new(why.away),
            Box::new(turn),
        ],
    );
    Ok(Waits(()))
}

/// Something waits for a person once the commit is there that it went into.
#[must_use = "whoever looks at what waits is told once it is there"]
pub struct Waits(());

impl Waits {
    pub fn told(self, cx: &Context) {
        cx.events.tell([Topic::new(UNWELL)]);
    }
}

static TOOK: std::sync::LazyLock<Histogram<f64>> = std::sync::LazyLock::new(|| {
    global::meter("app")
        .f64_histogram("app.tasks.duration")
        .with_unit("s")
        .with_description("how long a task took, by which it is and how it went")
        .build()
});
