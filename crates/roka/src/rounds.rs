//! What is done again and again: the system's own, and Roka's. Each stands in the database in one row, however often it fails: by
//! that, one instance does it at a time, and whoever looks sees since when it has not gone well.

use std::{collections::BTreeSet, panic::AssertUnwindSafe, sync::Arc, time::Duration};

use futures_util::FutureExt;
use jiff::{SignedDuration, Timestamp};
use roka_core::{Action, Caller, Context, Error, Reader, Result, When};
use roka_tasks::Late;
use roka_web::Job;
use tokio::{sync::watch, task::JoinSet};

/// So many at once in an instance: what takes long is put in as a task.
const AT_ONCE: usize = 4;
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
/// Taken up so often on end without a word of how it went, it is what ends the program: it is let be until its next time.
const SILENT: i64 = 3;
/// After so long in which one was due and nobody took it up, or did not go well, it is said.
const LONG: SignedDuration = SignedDuration::from_mins(5);
/// The next may be made known by a newer program, or left by an instance that ended.
const LOOKED: Duration = Duration::from_secs(10);

pub(crate) struct Rounds(pub(crate) Vec<Job>);

/// One this instance does now.
struct Taken {
    round: Job,
    /// When it was due.
    due: Timestamp,
    /// By which it is known that it is still this instance's.
    until: Timestamp,
    tries: i64,
    silent: i64,
}

impl Rounds {
    /// Each is known by its name, by which it is written down when it is due: two of one name would be one.
    pub fn new(roka: Vec<Job>, of_modules: Vec<Job>) -> anyhow::Result<Self> {
        let mut all = roka;
        all.extend(of_modules);
        let mut names = BTreeSet::new();
        let twice = all.iter().find(|job| !names.insert(job.name));
        if let Some(twice) = twice {
            anyhow::bail!("the round {} is there twice", twice.name);
        }
        Ok(Self(all))
    }

    /// Writes down those that are new: due by their calendar, or at once.
    pub async fn known(&self, cx: &Context) -> Result<()> {
        let now = cx.now();
        let (names, first): (Vec<&str>, Vec<Timestamp>) = self
            .0
            .iter()
            .map(|job| match job.when {
                When::Every(_) => (job.name, now),
                when @ (When::Daily(_)
                | When::WorkingDays(_)
                | When::Weekly(..)
                | When::Monthly(..)) => (job.name, when.next(now, &cx.zone)),
            })
            .unzip();
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let sql = "INSERT INTO roka.round (name, at) SELECT * FROM unnest($1::text[], $2::timestamptz[]) ON CONFLICT DO NOTHING";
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
        let mut under_way = JoinSet::new();
        while !*stop.borrow_and_update() {
            let free = AT_ONCE - under_way.len();
            let mut wait = LOOKED;
            if free > 0 {
                match self.take(&cx, free).await {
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
                Some(_) = under_way.join_next() => {}
                () = tokio::time::sleep(wait), if under_way.len() < AT_ONCE => {}
            }
        }
        while under_way.join_next().await.is_some() {}
    }

    /// Does all that are due, one after the other: what a test does after turning the clock.
    pub async fn work(&self, cx: &Context) -> Result<()> {
        self.known(cx).await?;
        for one in self.take(cx, self.0.len()).await?.0 {
            one.go(cx).await;
        }
        Ok(())
    }

    /// Takes so many of what is due, and gives when the next is.
    async fn take(&self, cx: &Context, most: usize) -> Result<(Vec<Taken>, Option<Timestamp>)> {
        let names: Vec<&str> = self.0.iter().map(|job| job.name).collect();
        let (now, most) = (cx.now(), i64::try_from(most).unwrap_or(i64::MAX));
        let until = now + LEASE;
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let rows = roka_database::rows(&db, "WITH due AS MATERIALIZED (SELECT name, at FROM roka.round WHERE name = ANY ($1) AND at <= $2 AND (until IS NULL OR until <= $2) ORDER BY at, name LIMIT $4 FOR UPDATE SKIP LOCKED) UPDATE roka.round r SET until = $3, tries = tries + 1, silent = silent + 1 FROM due WHERE r.name = due.name RETURNING r.name, due.at, r.tries, r.silent", &[&names, &now, &until, &most]).await?;
        let mut taken = Vec::with_capacity(rows.len());
        for row in &rows {
            let name: &str = row.try_get(0)?;
            let Some(round) = self.0.iter().find(|job| job.name == name) else {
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
        let next = "SELECT min(greatest(at, until)) FROM roka.round WHERE name = ANY ($1)";
        let next = db.query_one(next, &[&names]).await?.try_get(0)?;
        Ok((taken, next))
    }

    /// What nobody takes up, and what has not gone well for longer than a moment.
    pub async fn late(&self, cx: &Context) -> Result<Vec<Late>> {
        let names: Vec<&str> = self.0.iter().map(|job| job.name).collect();
        let sql = "SELECT count(*) FILTER (WHERE late), coalesce(extract(epoch FROM $2 - min(at) FILTER (WHERE late)), 0)::float8, array_agg(name ORDER BY name) FILTER (WHERE bad), array_agg(extract(epoch FROM $2 - since)::float8 ORDER BY name) FILTER (WHERE bad), array_agg(failed ORDER BY name) FILTER (WHERE bad)
FROM roka.round, LATERAL (SELECT failed IS NOT NULL AND since < $3 AS bad, at < $3 AND (until IS NULL OR until < $3) AS late) l WHERE name = ANY ($1)";
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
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

impl Taken {
    /// Does it, and writes down how it went.
    async fn go(self, cx: &Context) {
        let done = if self.silent > SILENT {
            Err(anyhow::anyhow!("the program ended {SILENT} times on end while it did it").into())
        } else {
            let doing = AssertUnwindSafe(self.does(cx)).catch_unwind();
            match tokio::time::timeout(WITHIN, doing).await {
                Ok(Ok(done)) => done,
                Ok(Err(_)) => Err(anyhow::anyhow!("it panicked").into()),
                Err(_) => Err(anyhow::anyhow!("it took too long").into()),
            }
        };
        if let Err(error) = self.settle(cx, done).await {
            // It is taken up again when it is no longer this instance's.
            tracing::error!(%error, round = self.round.name, "how a round went is not written down");
        }
    }

    async fn does(&self, cx: &Context) -> Result<()> {
        if let When::WorkingDays(_) = self.round.when {
            // By the day it was due on: what is made up for on a day off was due on a day worked.
            let (caller, action) = (Caller::system("roka.rounds"), Action::new(self.round.name));
            let db = Reader::begin(cx, caller, action).await?;
            if !db
                .is_working(cx.zone.to_datetime(self.due).date(), None)
                .await?
            {
                return Ok(());
            }
        }
        (self.round.run)(cx.clone()).await
    }

    async fn settle(&self, cx: &Context, done: Result<()>) -> Result<()> {
        let now = cx.now();
        let next = self.round.when.next(now, &cx.zone);
        let (name, until) = (self.round.name, self.until);
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let Err(error) = done else {
            let sql = "UPDATE roka.round SET at = $3, until = NULL, tries = 0, silent = 0, failed = NULL, away = NULL, since = NULL WHERE name = $1 AND until = $2";
            db.execute(sql, &[&name, &until, &next]).await?;
            return Ok(());
        };
        tracing::warn!(%error, round = name, tries = self.tries, "a round not done");
        let again = usize::try_from(self.tries - 1)
            .ok()
            .and_then(|nth| AGAIN.get(nth))
            .map(|wait| now + *wait)
            .filter(|at| *at < next && self.silent <= SILENT && error.refusal().is_none());
        let sql = "UPDATE roka.round SET at = $3, until = NULL, tries = CASE WHEN $4 THEN tries ELSE 0 END, silent = 0, failed = $5, away = $7, since = coalesce(since, $6) WHERE name = $1 AND until = $2";
        let (tried, why) = (again.is_some(), Error::to_string(&error));
        let away = roka_tasks::away(&error);
        db.execute(
            sql,
            &[
                &name,
                &until,
                &again.unwrap_or(next),
                &tried,
                &why,
                &now,
                &away,
            ],
        )
        .await?;
        Ok(())
    }
}
