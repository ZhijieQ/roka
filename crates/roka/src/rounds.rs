//! What is done again and again: the system's own, and Roka's. Each stands in the database in one row, however often it fails: by
//! that, one instance does it at a time, and whoever looks sees since when it has not gone well.

use std::{
    collections::BTreeSet,
    panic::AssertUnwindSafe,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use futures_util::FutureExt;
use jiff::{SignedDuration, Timestamp};
use opentelemetry::{KeyValue, global, metrics::Histogram};
use roka_core::{Action, Caller, Context, Error, Reader, Result, Round, When};
use roka_tasks::Late;
use tokio::{sync::watch, task::JoinSet};
use tokio_postgres::types::ToSql;

/// So many of the system's at once in an instance, and so many of Roka's own beside them: what a system has done at night does not keep
/// back what sends webhooks and reminds. What takes long is put in as a task.
const AT_ONCE: usize = 4;
const OF_ROKA: usize = 2;
/// One that takes longer than this is told of while it does: others wait for its place.
const A_WHILE: Duration = Duration::from_mins(1);
const WITHIN: Duration = Duration::from_mins(15);
/// Until when one taken up is not for another instance.
const LEASE: SignedDuration = SignedDuration::from_mins(16);
/// When it is tried again after it failed, if its next time is not before that.
const AGAIN: [SignedDuration; 5] = [
    SignedDuration::from_mins(1),
    SignedDuration::from_mins(5),
    SignedDuration::from_mins(30),
    SignedDuration::from_hours(2),
    SignedDuration::from_hours(8),
];
const LONGEST: SignedDuration = SignedDuration::from_hours(8);
/// Taken up so often on end without a word of how it went, it is what ends the program: it is let be until its next time.
const SILENT: i64 = 3;
/// After so long in which one was due and nobody took it up, or did not go well, it is said.
const LONG: SignedDuration = SignedDuration::from_mins(5);
/// The next may be made known by a newer program, or left by an instance that ended.
const LOOKED: Duration = Duration::from_secs(10);

pub(crate) struct Rounds {
    pub all: Vec<Round>,
    /// So many of them, the first, are Roka's own.
    own: usize,
}

/// One this instance does now.
struct Taken {
    round: Round,
    /// The first of its times that is not done.
    due: Timestamp,
    /// By which it is known that it is still this instance's.
    until: Timestamp,
    tries: i64,
    silent: i64,
}

impl Rounds {
    /// Each is known by its name, by which it is written down when it is due: two of one name would be one.
    /// `theirs` names those that the system brings itself.
    pub fn new(all: Vec<Round>, theirs: &BTreeSet<&'static str>) -> anyhow::Result<Self> {
        let mut names = BTreeSet::new();
        let twice = all.iter().find(|job| !names.insert(job.name));
        if let Some(twice) = twice {
            anyhow::bail!("the round {} is there twice", twice.name);
        }
        let (mut all, of_system): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|job| !theirs.contains(job.name));
        let own = all.len();
        all.extend(of_system);
        Ok(Self { all, own })
    }

    /// Writes down those that are new: due by their calendar, or at once.
    pub async fn known(&self, cx: &Context) -> Result<()> {
        self.known_from(cx, cx.now()).await
    }

    /// As if each were new at this moment, whatever was written down of it: for a seed, which goes through a past of its own.
    pub async fn anew(&self, cx: &Context, from: Timestamp) -> Result<()> {
        let names = names_of(&self.all);
        let sql = "DELETE FROM roka.round WHERE name = ANY ($1)";
        cx.write.get().await?.execute(sql, &[&names]).await?;
        self.known_from(cx, from).await
    }

    async fn known_from(&self, cx: &Context, now: Timestamp) -> Result<()> {
        let (names, first): (Vec<&str>, Vec<Timestamp>) = self
            .all
            .iter()
            .map(|job| match job.when {
                When::Every(_) => (job.name, now),
                when @ (When::Daily(_)
                | When::WorkingDays(_)
                | When::Weekly(..)
                | When::Monthly(..)) => (job.name, when.next(now, &cx.zone)),
            })
            .unzip();
        let db = cx.write.get().await?;
        let sql = "INSERT INTO roka.round (name, due, at) SELECT name, at, at FROM unnest($1::text[], $2::timestamptz[]) AS n(name, at) ON CONFLICT DO NOTHING";
        db.execute(sql, &[&names, &first]).await?;
        Ok(())
    }

    /// Does each when it is due, until `stop` says so, and finishes what it took up.
    pub async fn run(self: Arc<Self>, cx: Context, mut stop: watch::Receiver<bool>) {
        while let Err(error) = self.known(&cx).await {
            tracing::error!(%error, "rounds");
            tokio::select! {
                _ = stop.changed() => return,
                () = tokio::time::sleep(LOOKED) => {}
            }
        }
        let (of_roka, of_system) = self.all.split_at(self.own);
        tokio::join!(
            keep_doing(of_roka, OF_ROKA, &cx, stop.clone()),
            keep_doing(of_system, AT_ONCE, &cx, stop)
        );
    }

    /// Does all that are due, one after the other: what a test does after turning the clock.
    pub async fn work(&self, cx: &Context) -> Result<()> {
        self.known(cx).await?;
        loop {
            // What was missed is made up for one after the other.
            let taken = take(&self.all, cx, self.all.len()).await?.0;
            if taken.is_empty() {
                return Ok(());
            }
            for one in taken {
                one.go(cx).await;
            }
        }
    }

    /// What nobody takes up, and what has not gone well for longer than a moment.
    pub async fn late(&self, cx: &Context) -> Result<Vec<Late>> {
        let names = names_of(&self.all);
        let sql = "SELECT count(*) FILTER (WHERE late), coalesce(extract(epoch FROM $2 - min(at) FILTER (WHERE late)), 0)::float8, array_agg(name ORDER BY name) FILTER (WHERE bad), array_agg(extract(epoch FROM $2 - since)::float8 ORDER BY name) FILTER (WHERE bad), array_agg(failed ORDER BY name) FILTER (WHERE bad)
FROM roka.round, LATERAL (SELECT failed IS NOT NULL AND since < $3 AS bad, at < $3 AND (until IS NULL OR until < $3) AS late) l WHERE name = ANY ($1) AND paused_at IS NULL";
        let db = cx.write.get().await?;
        let row = db
            .query_one(sql, &[&names, &cx.now(), &(cx.now() - LONG)])
            .await?;
        let mut all = Vec::new();
        let due: i64 = row.try_get(0)?;
        if due > 0 {
            all.push(Late {
                what: "rounds".to_owned(),
                due,
                oldest: row.try_get(1)?,
                why: "no instance does what is done at its time: none has `rounds` in APP_DOES"
                    .into(),
            });
        }
        let bad: Option<Vec<String>> = row.try_get(2)?;
        let since: Option<Vec<f64>> = row.try_get(3)?;
        let why: Option<Vec<String>> = row.try_get(4)?;
        let bad = bad.into_iter().flatten().zip(since.into_iter().flatten());
        for ((name, oldest), why) in bad.zip(why.into_iter().flatten()) {
            all.push(Late {
                what: format!("the round {name}"),
                due: 1,
                oldest,
                why: format!("it goes wrong each time: {why}").into(),
            });
        }
        Ok(all)
    }
}

fn names_of(rounds: &[Round]) -> Vec<&str> {
    rounds.iter().map(|job| job.name).collect()
}

/// Does each of these when it is due, `most` at once.
async fn keep_doing(rounds: &[Round], most: usize, cx: &Context, mut stop: watch::Receiver<bool>) {
    if rounds.is_empty() {
        return;
    }
    let (mut under_way, mut woken) = (JoinSet::new(), cx.woken.subscribe());
    while !*stop.borrow_and_update() {
        woken.borrow_and_update(); // whoever has one done now wakes it again
        let free = most - under_way.len();
        let mut wait = LOOKED;
        if free > 0 {
            match take(rounds, cx, free).await {
                Ok((taken, next)) => {
                    if let Some(next) = next {
                        wait = Duration::try_from(next - cx.now()).unwrap_or_default();
                        wait = wait.clamp(Duration::from_millis(100), LOOKED);
                    }
                    for one in taken {
                        let cx = cx.clone();
                        under_way.spawn(async move { one.go(&cx).await });
                    }
                }
                Err(error) => tracing::error!(%error, "rounds"),
            }
        }
        tokio::select! {
            _ = stop.changed() => {}
            _ = woken.changed(), if under_way.len() < most => {}
            Some(_) = under_way.join_next() => {}
            () = tokio::time::sleep(wait), if under_way.len() < most => {}
        }
    }
    while under_way.join_next().await.is_some() {}
}

/// Takes so many of what is due, and gives when the next is.
async fn take(
    rounds: &[Round],
    cx: &Context,
    most: usize,
) -> Result<(Vec<Taken>, Option<Timestamp>)> {
    let names = names_of(rounds);
    let (now, most) = (cx.now(), i64::try_from(most).unwrap_or(i64::MAX));
    let until = now + LEASE;
    let db = cx.write.get().await?;
    let rows = roka_database::rows(&db, "WITH due AS MATERIALIZED (SELECT name, due FROM roka.round WHERE name = ANY ($1) AND at <= $2 AND paused_at IS NULL AND (until IS NULL OR until <= $2) ORDER BY at, name LIMIT $4 FOR UPDATE SKIP LOCKED) UPDATE roka.round r SET until = $3, tries = tries + 1, silent = silent + 1 FROM due WHERE r.name = due.name RETURNING r.name, due.due, r.tries, r.silent", &[&names, &now, &until, &most]).await?;
    let mut taken = Vec::with_capacity(rows.len());
    for row in &rows {
        let name: &str = row.try_get(0)?;
        let Some(round) = rounds.iter().find(|job| job.name == name) else {
            continue; // it was asked for by name
        };
        taken.push(Taken {
            round: round.clone(),
            due: row.try_get(1)?,
            until,
            tries: row.try_get(2)?,
            silent: row.try_get(3)?,
        });
    }
    let next = "SELECT min(greatest(at, until)) FROM roka.round WHERE name = ANY ($1) AND paused_at IS NULL";
    let next = db.query_one(next, &[&names]).await?.try_get(0)?;
    Ok((taken, next))
}

/// Tells of one that takes long while it still does, for by then others wait for it.
async fn said_after<T>(round: &str, doing: impl Future<Output = T>) -> T {
    tokio::pin!(doing);
    if let Ok(done) = tokio::time::timeout(A_WHILE, &mut doing).await {
        return done;
    }
    tracing::warn!(
        round,
        "a round takes longer than a minute, and holds a place others wait for: what takes long is put in as a task (tx.put_in)"
    );
    doing.await
}

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    global::meter("app")
        .f64_histogram("app.rounds.duration")
        .with_unit("s")
        .with_description("how long what is done by the clock took, by which it is and how it went")
        .build()
});

impl Taken {
    /// Does it, and writes down how it went.
    async fn go(self, cx: &Context) {
        let begun = Instant::now();
        let (time, over) = self.time(cx.now(), &cx.zone);
        if over > 0 {
            let (round, first) = (self.round.name, self.due);
            tracing::error!(round, %first, over, "so many of its times are too long gone to be made up for");
        }
        let done = if self.silent > SILENT {
            Err(anyhow::anyhow!("the program ended {SILENT} times on end while it did it").into())
        } else {
            let doing = AssertUnwindSafe(self.does(cx)).catch_unwind();
            let doing = said_after(self.round.name, doing);
            match tokio::time::timeout(WITHIN, doing).await {
                Ok(Ok(done)) => done,
                Ok(Err(_)) => Err(anyhow::anyhow!("it panicked").into()),
                Err(_) => Err(anyhow::anyhow!("it took too long").into()),
            }
        };
        let labels = [
            KeyValue::new("round", self.round.name),
            KeyValue::new("outcome", if done.is_ok() { "done" } else { "failed" }),
        ];
        TOOK.record(begun.elapsed().as_secs_f64(), &labels);
        let settled = match done {
            Ok(()) => self.went(cx, time, begun.elapsed()).await,
            Err(error) => self.failed(cx, time, &error).await,
        };
        if let Err(error) = settled {
            // It is taken up again when it is no longer this instance's.
            tracing::error!(%error, round = self.round.name, "how a round went is not written down");
        }
    }

    /// For which of its times it is done, and how many before that one are left out: the first where each is made up for, else the
    /// last.
    fn time(&self, now: Timestamp, zone: &jiff::tz::TimeZone) -> (Timestamp, usize) {
        let (times, over) = self.round.since(self.due, now, zone);
        if self.round.each_missed.is_some() {
            (times.first().copied().unwrap_or(self.due), over)
        } else {
            (times.last().copied().unwrap_or(self.due), 0)
        }
    }

    async fn does(&self, cx: &Context) -> Result<()> {
        let (time, _) = self.time(cx.now(), &cx.zone);
        let When::WorkingDays(_) = self.round.when else {
            return self.round.go(cx, time).await;
        };
        // By the day it was due on: what is made up for on a day off was due on a day worked.
        let times = if self.round.each_missed.is_some() {
            vec![time]
        } else {
            self.round.since(self.due, cx.now(), &cx.zone).0
        };
        let worked = {
            let (caller, action) = (Caller::system("roka.rounds"), Action::new(self.round.name));
            let calendar = Reader::begin(cx, caller, action)
                .await?
                .calendar(None)
                .await?;
            let works = |at: &&Timestamp| calendar.works(cx.zone.to_datetime(**at).date());
            times.iter().rev().find(works).copied()
        };
        match worked {
            Some(time) => self.round.go(cx, time).await,
            None => Ok(()),
        }
    }

    async fn went(&self, cx: &Context, time: Timestamp, took: Duration) -> Result<()> {
        let now = cx.now();
        let from = if self.round.each_missed.is_some() {
            time
        } else {
            now
        };
        let next = self.round.after(from, &cx.zone);
        let sql = "UPDATE roka.round SET due = $3, at = $3, until = NULL, tries = 0, silent = 0, failed = NULL, away = NULL, since = NULL, went = $4, took = $5 WHERE name = $1 AND until = $2";
        let db = cx.write.get().await?;
        let with: [&(dyn ToSql + Sync); 5] = [
            &self.round.name,
            &self.until,
            &next,
            &now,
            &took.as_secs_f64(),
        ];
        db.execute(sql, &with).await?;
        Ok(())
    }

    async fn failed(&self, cx: &Context, time: Timestamp, error: &Error) -> Result<()> {
        let (now, name) = (cx.now(), self.round.name);
        tracing::warn!(%error, round = name, tries = self.tries, "a round not done");
        let wait = usize::try_from(self.tries - 1)
            .ok()
            .and_then(|nth| AGAIN.get(nth));
        let next = self.round.after(now, &cx.zone);
        let (at, due, tried) = if self.round.each_missed.is_some() {
            // It is not passed over: the times after it wait for it, and each of them has it tried once more.
            let wait = wait.filter(|_| self.silent <= SILENT).unwrap_or(&LONGEST);
            (next.min(now + *wait), time, true)
        } else {
            let again = wait
                .map(|wait| now + *wait)
                .filter(|at| *at < next && self.silent <= SILENT && error.refusal().is_none());
            (
                again.unwrap_or(next),
                again.map_or(next, |_| self.due),
                again.is_some(),
            )
        };
        let sql = "UPDATE roka.round SET at = $3, due = $8, until = NULL, tries = CASE WHEN $4 THEN tries ELSE 0 END, silent = 0, failed = $5, away = $7, since = coalesce(since, $6) WHERE name = $1 AND until = $2";
        let (why, away) = (Error::to_string(error), roka_tasks::away(error));
        let db = cx.write.get().await?;
        let with: [&(dyn ToSql + Sync); 8] =
            [&name, &self.until, &at, &tried, &why, &now, &away, &due];
        db.execute(sql, &with).await?;
        Ok(())
    }
}
