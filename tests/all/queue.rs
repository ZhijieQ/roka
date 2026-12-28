//! Who has his turn when much is due, what is done once however often it is put in, and what is done again and again.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
    time::Duration,
};

use roka::{
    prelude::*,
    tasks::{Job, Lane, Places, Task},
};
use roka_testing::{SignedDuration, TestApp, json};
use tokio::sync::{Notify, Semaphore, watch};

use crate::until;

/// How it goes in one test: what is done waits to be let go, and is counted.
struct Seen {
    slow: AtomicU32,
    begun: Semaphore,
    go: Notify,
    quick: Notify,
    stock: AtomicU32,
    fails: AtomicBool,
    rounds: AtomicU32,
    /// Under which number and which run each of the stock was done.
    runs: std::sync::Mutex<Vec<(i64, uuid::Uuid)>>,
}

impl Seen {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            slow: AtomicU32::new(0),
            begun: Semaphore::new(0),
            go: Notify::new(),
            quick: Notify::new(),
            stock: AtomicU32::new(0),
            fails: AtomicBool::new(false),
            rounds: AtomicU32::new(0),
            runs: std::sync::Mutex::default(),
        })
    }
    /// One more has begun.
    async fn begun(&self) {
        self.begun.acquire().await.unwrap().forget();
    }
}

struct Went(Arc<Seen>);
fn went(job: &Job) -> Result<Arc<Seen>> {
    Ok(job.shared::<Went>()?.0.clone())
}

/// Lasts until it is let go.
#[derive(Serialize, Deserialize)]
struct Slow {}
impl Task for Slow {
    const NAME: &'static str = "queue.slow";
    async fn run(self, job: Job) -> Result<()> {
        let seen = went(&job)?;
        seen.slow.fetch_add(1, SeqCst);
        seen.begun.add_permits(1);
        std::future::pending().await
    }
}

#[derive(Serialize, Deserialize)]
struct Quick {}
impl Task for Quick {
    const NAME: &'static str = "queue.quick";
    async fn run(self, job: Job) -> Result<()> {
        went(&job)?.quick.notify_one();
        Ok(())
    }
}

/// Reckons the stock of a thing anew.
#[derive(Serialize, Deserialize)]
struct Stock {
    of: String,
}
impl Task for Stock {
    const NAME: &'static str = "queue.stock";
    const AGAIN: &'static [Duration] = &[Duration::from_mins(1)];
    fn key(&self) -> Option<String> {
        Some(self.of.clone())
    }
    async fn run(self, job: Job) -> Result<()> {
        let seen = went(&job)?;
        seen.stock.fetch_add(1, SeqCst);
        seen.runs.lock().unwrap().push((job.id(), job.run_id()));
        if self.of == "held" {
            seen.begun.add_permits(1);
            seen.go.notified().await;
        }
        if self.of == "in steps" && job.so_far::<u32>()?.is_none() {
            seen.begun.add_permits(1);
            seen.go.notified().await;
            job.step(1, 2, &1).await?;
            seen.begun.add_permits(1);
            return std::future::pending().await;
        }
        if seen.fails.load(SeqCst) {
            return Err(std::io::Error::other("not today").into());
        }
        Ok(())
    }
}

/// Puts in a quick one with its end: `held` after it was seen to have begun, `fails` not at all.
#[derive(Serialize, Deserialize)]
struct Last {
    how: String,
}
impl Task for Last {
    const NAME: &'static str = "queue.last";
    const AGAIN: &'static [Duration] = &[Duration::from_mins(1)];
    fn key(&self) -> Option<String> {
        Some(self.how.clone())
    }
    async fn run(self, job: Job) -> Result<()> {
        let seen = went(&job)?;
        if self.how == "held" {
            seen.begun.add_permits(1);
            seen.go.notified().await;
        }
        if self.how == "fails" {
            job.in_vain(|tx| async move {
                tx.note("why", "a test");
                Ok(())
            })
            .await?;
        }
        let fails = self.how == "fails";
        job.finish(|tx| async move {
            tx.enqueue(Quick {})?;
            if fails {
                return Err(std::io::Error::other("not today").into());
            }
            Ok(())
        })
        .await?;
        // It stands as done, whatever becomes of the program that did it.
        Err(std::io::Error::other("it ended here").into())
    }
}

#[derive(Deserialize, Schema)]
struct Many {
    which: String,
    n: u32,
}

async fn puts_in(tx: Tx, Json(many): Json<Many>) -> Result<()> {
    for _ in 0..many.n {
        match many.which.as_str() {
            "slow" => tx.enqueue(Slow {})?,
            "quick" => tx.enqueue(Quick {})?,
            of => match of.strip_prefix("last ") {
                Some(how) => tx.enqueue(Last {
                    how: how.to_owned(),
                })?,
                None => tx.enqueue(Stock { of: of.to_owned() })?,
            },
        }
    }
    Ok(())
}

async fn start(seen: &Arc<Seen>) -> TestApp {
    start_with(seen, &[]).await
}

async fn start_with(seen: &Arc<Seen>, settings: &[(&str, &str)]) -> TestApp {
    TestApp::start(app_of(seen), settings).await
}

fn app_of(seen: &Arc<Seen>) -> App {
    let (round, seen) = (seen.clone(), seen.clone());
    let module = Module::new("queue")
        .routes([post("/api/puts-in", SIGNED_IN, puts_in)])
        .task::<Slow>()
        .task::<Quick>()
        .task::<Stock>()
        .task::<Last>()
        .round(Round::every(
            Duration::from_hours(3),
            "queue.round",
            move |_| {
                let seen = round.clone();
                async move {
                    seen.rounds.fetch_add(1, SeqCst);
                    if seen.fails.load(SeqCst) {
                        return Err(std::io::Error::other("not today").into());
                    }
                    Ok(())
                }
            },
        ));
    App::new("queue", "0.1.0").module(module).share(Went(seen))
}

async fn put_in(app: &TestApp, which: &str, n: u32) {
    let ann = app.admin().await;
    let many = json!({"which": which, "n": n});
    ann.post("/api/puts-in", many).await.ok();
}

/// Within five seconds, or the test is over.
async fn soon(what: &str, waited: impl Future<Output = ()>) {
    let waited = tokio::time::timeout(Duration::from_secs(5), waited).await;
    assert!(waited.is_ok(), "{what}");
}

/// A kind of which there is much, and that is slow, leaves places for the others; and what is put in while nothing is due is
/// done at once, not when it is looked again.
#[tokio::test]
async fn one_kind_does_not_keep_the_others_waiting() {
    let seen = Seen::new();
    let app = start(&seen).await;
    put_in(&app, "slow", 100).await;
    let (stop, stops) = watch::channel(false);
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let (_given, places) = watch::channel(Places::of([(Lane::Io, 4)]));
    let runs = tokio::spawn(async move { queue.run(&cx, &places, &stops).await });
    for _ in 0..3 {
        soon("three of four places", seen.begun()).await;
    }
    for _ in 0..3 {
        let began = std::time::Instant::now();
        put_in(&app, "quick", 1).await;
        soon("the quick one", seen.quick.notified()).await;
        assert!(began.elapsed() < Duration::from_secs(2), "it was not woken");
    }
    assert_eq!(seen.slow.load(SeqCst), 3, "and never the fourth");
    let doing: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_tasks.task WHERE until IS NOT NULL AND name = 'queue.slow'",
            &[],
        )
        .await;
    assert_eq!(doing, [3], "no more is taken than there is a place for");
    drop(stop);
    runs.abort();
}

/// So much was done that is not cleared away yet, for a report that was begun before still sees it.
struct Done {
    owner: roka_testing::DatabaseClient,
    _report: roka_testing::DatabaseClient,
    pages: i64,
    read: i64,
}

impl Done {
    async fn much(app: &TestApp) -> Self {
        let owner = app.owner_connection().await;
        let hour_ago = app.context().now() - SignedDuration::from_hours(1);
        let done = "INSERT INTO roka_tasks.task (name, input, cause, at) SELECT 'queue.quick', '{}', 'test', $1 FROM generate_series(1, 100000)";
        owner.execute(done, &[&hour_ago]).await.unwrap();
        let report = app.owner_connection().await;
        let begins = "BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM roka_tasks.task";
        report.batch_execute(begins).await.unwrap();
        let gone = "DELETE FROM roka_tasks.task WHERE at = $1";
        owner.execute(gone, &[&hour_ago]).await.unwrap();
        let mut done = Self {
            owner,
            _report: report,
            pages: 0,
            read: 0,
        };
        let counted =
            "SELECT n_tup_del FROM pg_stat_all_tables WHERE relid = 'roka_tasks.task'::regclass";
        until::holds("the deleting is counted", async || {
            done.asks(counted).await == 100_000
        })
        .await;
        // The first look of all goes through it, and so does the next, which may go on from there once whoever wrote on this server is done.
        app.work().await;
        let over = "SELECT (next_xid <= pg_snapshot_xmin(pg_current_snapshot()))::int::bigint FROM roka_tasks.look";
        until::holds("whoever wrote then is done", async || {
            done.asks(over).await == 1
        })
        .await;
        app.work().await;
        assert!(done.asks("SELECT seen FROM roka_tasks.look").await >= 100_000);
        done.pages = done
            .asks("SELECT pg_relation_size('roka_tasks.task') / 8192")
            .await;
        done.read = done.asks(Self::READ).await;
        done
    }

    const READ: &str = "SELECT heap_blks_hit + heap_blks_read FROM pg_statio_all_tables WHERE relid = 'roka_tasks.task'::regclass";

    async fn asks(&self, sql: &str) -> i64 {
        self.owner.query_one(sql, &[]).await.unwrap().get(0)
    }

    /// How often the program went through all of it since, which ends its connections.
    async fn gone_through(&self, app: &TestApp) -> i64 {
        app.context().write.close();
        let left = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND application_name <> '' AND pid <> pg_backend_pid() AND state <> 'idle in transaction'";
        until::holds("each says at its end what it read", async || {
            self.asks(left).await == 0
        })
        .await;
        (self.asks(Self::READ).await - self.read) / self.pages
    }
}

/// Who looks for the next does not go through what was done each time.
#[tokio::test]
async fn what_was_done_is_not_gone_through_for_the_next() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let done = Done::much(&app).await;
    let (stop, stops) = watch::channel(false);
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let (_given, places) = watch::channel(Places::of([(Lane::Io, 4)]));
    let runs = tokio::spawn(async move { queue.run(&cx, &places, &stops).await });
    for _ in 0..100 {
        app.later(SignedDuration::from_secs(1));
        put_in(&app, "quick", 1).await;
        soon("the quick one", seen.quick.notified()).await;
    }
    stop.send_replace(true);
    runs.await.unwrap();
    let times = done.gone_through(&app).await;
    assert!(times < 10, "it was all gone through {times} times for 100");
}

/// Nor does a program that begins, nor whoever finds what another left; and he misses nothing of it.
#[tokio::test]
async fn what_was_done_is_not_gone_through_by_a_program_that_begins() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let done = Done::much(&app).await;
    for _ in 0..20 {
        let left = "INSERT INTO roka_tasks.task (name, input, cause, at, until) VALUES ('queue.quick', '{}', 'test', $1, $2)";
        let until = app.now() + SignedDuration::from_mins(2);
        done.owner
            .execute(left, &[&app.now(), &until])
            .await
            .unwrap();
        app.later(SignedDuration::from_mins(3));
        let (stop, stops) = watch::channel(false);
        let (queue, cx) = (app.program.queue.clone(), app.context().clone());
        let (_given, places) = watch::channel(Places::of([(Lane::Io, 4)]));
        let runs = tokio::spawn(async move { queue.run(&cx, &places, &stops).await });
        soon("what another left", seen.quick.notified()).await;
        stop.send_replace(true);
        runs.await.unwrap();
    }
    let times = done.gone_through(&app).await;
    assert!(times < 10, "it was all gone through {times} times for 20");
}

/// Nor does who counts what waits; and he counts what was put in since.
#[tokio::test]
async fn what_was_done_is_not_gone_through_to_count_what_waits() {
    let app = start(&Seen::new()).await;
    let done = Done::much(&app).await;
    let late = async || {
        let all = app.program.unattended().await.unwrap();
        let of = all.into_iter().find(|one| one.what == "io");
        of.map_or(0, |one| one.due)
    };
    assert_eq!(late().await, 0);
    put_in(&app, "quick", 3).await;
    app.later(SignedDuration::from_mins(6));
    for _ in 0..50 {
        assert_eq!(late().await, 3);
    }
    let times = done.gone_through(&app).await;
    assert!(times < 10, "it was all gone through {times} times for 50");
}

/// A program that ended took up something, and there is none that takes it up again: that is said.
#[tokio::test]
async fn what_a_program_left_and_nobody_takes_up_is_late() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let late = async || {
        let all = app.program.unattended().await.unwrap();
        let of = all.into_iter().find(|one| one.what == "io");
        of.map(|one| one.due)
    };
    put_in(&app, "held", 1).await;
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let works = tokio::spawn(async move { queue.work(&cx).await });
    soon("it is taken up", seen.begun()).await;
    works.abort();
    app.later(SignedDuration::from_mins(6));
    assert_eq!(late().await, None, "it may still be done");
    app.later(SignedDuration::from_hours(24));
    assert_eq!(late().await, Some(1));
}

/// A transaction puts in one and has another be due earlier, and is committed only long after: whoever looks for tasks has gone past
/// both by then, and nobody tells him.
#[tokio::test]
async fn what_is_committed_late_is_done() {
    const STOCK: &str = "INSERT INTO roka_tasks.task (name, key, input, cause, at) VALUES ('queue.stock', $1, jsonb_build_object('of', $1::text), 'test', $2)";
    let seen = Seen::new();
    let app = start(&seen).await;
    let (owner, now) = (app.owner_connection().await, app.now());
    let (before, after) = (
        now - SignedDuration::from_hours(1),
        now + SignedDuration::from_hours(9),
    );
    owner.execute(STOCK, &[&"for later", &after]).await.unwrap();
    owner.batch_execute("BEGIN").await.unwrap();
    owner.execute(STOCK, &[&"late", &before]).await.unwrap();
    let sooner = "UPDATE roka_tasks.task SET at = $1 WHERE key = 'for later'";
    owner.execute(sooner, &[&before]).await.unwrap();
    for _ in 0..3 {
        put_in(&app, "a", 1).await;
        assert_eq!(app.work().await, 1);
    }
    owner.batch_execute("COMMIT").await.unwrap();
    assert_eq!(app.work().await, 2);
    assert_eq!(stocks(&app).await, [""; 0]);
}

/// The clock of the machine was a day ahead and is set right while a task is done: from its next step on it is its program's by the right
/// clock, and left there, it is taken up again by that.
#[tokio::test]
async fn what_is_left_after_the_clock_was_turned_back_is_done() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let right = app.now();
    app.later(SignedDuration::from_hours(24));
    for _ in 0..3 {
        put_in(&app, "a", 1).await;
        assert_eq!(app.work().await, 1);
    }
    put_in(&app, "in steps", 1).await;
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let works = tokio::spawn(async move { queue.work(&cx).await });
    soon("it is taken up", seen.begun()).await;
    app.clock().set(right);
    seen.go.notify_one();
    soon("its first step is done", seen.begun()).await;
    works.abort();
    app.later(SignedDuration::from_mins(6));
    assert_eq!(app.work().await, 1);
    assert_eq!(stocks(&app).await, [""; 0]);
}

/// A dump was brought back into another server, whose transactions have lower numbers than those written down in it: a look goes on
/// from the last one there too, and does not begin anew each time.
#[tokio::test]
async fn a_look_goes_on_in_a_database_brought_back_elsewhere() {
    let app = start(&Seen::new()).await;
    put_in(&app, "a", 1).await;
    assert_eq!(app.work().await, 1);
    let owner = app.owner_connection().await;
    let elsewhere = "UPDATE roka_tasks.look SET next_xid = '4611686018427387904'";
    owner.execute(elsewhere, &[]).await.unwrap();
    put_in(&app, "b", 1).await;
    assert_eq!(app.work().await, 1);
    let last = "SELECT last_value FROM roka_tasks.task_number";
    let last: i64 = owner.query_one(last, &[]).await.unwrap().get(0);
    until::holds("a look got past it", async || {
        app.work().await;
        let seen = "SELECT seen FROM roka_tasks.look";
        owner.query_one(seen, &[]).await.unwrap().get::<_, i64>(0) >= last
    })
    .await;
}

/// The database ended itself before a taking was on its disk, and the program that has it goes on: it says nothing any more of what
/// another took up since.
#[tokio::test]
async fn a_taking_the_database_forgot_is_nobodys() {
    let seen = Seen::new();
    let app = start(&seen).await;
    put_in(&app, "held", 1).await;
    let works = || {
        let (queue, cx) = (app.program.queue.clone(), app.context().clone());
        tokio::spawn(async move { queue.work(&cx).await })
    };
    let first = works();
    soon("the first has it", seen.begun()).await;
    let forgets = "UPDATE roka_tasks.task SET tries = 0, silent = 0, until = NULL, hold = NULL";
    let owner = app.owner_connection().await;
    owner.execute(forgets, &[]).await.unwrap();
    let second = works();
    soon("the second has it", seen.begun()).await;
    seen.go.notify_one();
    first.await.unwrap().unwrap();
    assert_eq!(stocks(&app).await, ["held 1 f"], "the second still does it");
    seen.go.notify_one();
    second.await.unwrap().unwrap();
    assert_eq!(stocks(&app).await, [""; 0]);
}

/// A database of the version before is brought up to date while its program is at work, at nine o'clock: whatever it had is done once,
/// when it is due, and what that program still ends is not done again.
#[tokio::test]
async fn what_a_version_before_put_in_goes_on() {
    const STOOD: &str = "INSERT INTO roka_tasks.task (name, key, input, cause, at, doing, tries, silent, again, failed, since, stopped)
      SELECT 'queue.stock', of, jsonb_build_object('of', of), 'test', at::timestamptz, doing, tries, CASE WHEN doing THEN 1 ELSE 0 END, again::timestamptz, failed, CASE WHEN failed IS NOT NULL THEN timestamptz '2027-01-04T08:00:00Z' END, stopped
      FROM (VALUES
        ('waits', '2027-01-04T08:59:00Z', false, 0, NULL, NULL, false),
        ('for later', '2027-01-04T10:00:00Z', false, 0, NULL, NULL, false),
        ('at work', '2027-01-04T09:10:00Z', true, 1, NULL, NULL, false),
        ('ends', '2027-01-04T09:10:00Z', true, 1, NULL, NULL, false),
        ('put in again since', '2027-01-04T09:10:00Z', true, 1, NULL, NULL, false),
        ('put in again before', '2027-01-04T09:10:00Z', true, 1, '2027-01-04T09:00:00Z', NULL, false),
        ('left', '2027-01-04T08:59:00Z', true, 1, NULL, NULL, false),
        ('failed', '2027-01-04T09:30:00Z', false, 2, NULL, 'not today', false),
        ('given up', '2027-01-04T08:30:00Z', false, 9, NULL, 'never', true)
      ) AS stood(of, at, doing, tries, again, failed, stopped);
      INSERT INTO roka.round (name, due, at, until, tries, silent) VALUES ('queue.round', '2027-01-04T09:00:00Z', '2027-01-04T09:00:00Z', '2027-01-04T09:10:00Z', 1, 1)";
    /// What the program before says of what it did.
    const ENDS: &str = "DELETE FROM roka_tasks.task WHERE key = $1 AND tries = 1 AND NOT stopped AND again IS NULL";
    let seen = Seen::new();
    let before = ("tasks", "20261228131410_until.sql");
    let app = TestApp::upgraded(app_of(&seen), &[], before, STOOD).await;
    let ids: Vec<i64> = app
        .sql("SELECT id FROM roka_tasks.task ORDER BY key", &[])
        .await;
    let keys: Vec<String> = app
        .sql("SELECT key FROM roka_tasks.task ORDER BY key", &[])
        .await;
    assert_eq!(keys.len(), 9);
    let done = async || {
        app.work().await;
        let runs = std::mem::take(&mut *seen.runs.lock().unwrap());
        let of = |(id, _): (i64, _)| keys[ids.iter().position(|one| *one == id).unwrap()].clone();
        let mut all: Vec<_> = runs.into_iter().map(of).collect();
        all.sort();
        all
    };
    app.rounds().await;
    assert_eq!(done().await, ["left", "waits"]);
    put_in(&app, "put in again since", 1).await;
    let owner = app.owner_connection().await;
    let ends = async |of: &str| owner.execute(ENDS, &[&of]).await.unwrap();
    assert_eq!(ends("ends").await, 1);
    assert_eq!(
        ends("put in again since").await,
        0,
        "it may not have seen it"
    );
    assert_eq!(done().await, [""; 0]);
    assert_eq!(seen.rounds.load(SeqCst), 0);
    app.later(SignedDuration::from_mins(11));
    app.rounds().await;
    assert_eq!(seen.rounds.load(SeqCst), 1);
    let twice = ["at work", "put in again before", "put in again since"];
    assert_eq!(done().await, twice);
    app.later(SignedDuration::from_mins(20));
    assert_eq!(done().await, ["failed"]);
    app.later(SignedDuration::from_mins(30));
    assert_eq!(done().await, ["for later"]);
    let given_up = ids[keys.iter().position(|one| one == "given up").unwrap()];
    let again = format!("/api/tasks/{given_up}/retry");
    let ann = app.admin().await;
    ann.post(&again, json!({"why": "a test"})).await.ok();
    assert_eq!(done().await, ["given up"]);
    app.later(SignedDuration::from_hours(1));
    assert_eq!(done().await, [""; 0]);
    assert_eq!(stocks(&app).await, [""; 0]);
}

async fn stocks(app: &TestApp) -> Vec<String> {
    app.sql(
        "SELECT concat_ws(' ', key, tries, stopped) FROM roka_tasks.task WHERE name = 'queue.stock' ORDER BY key",
        &[],
    )
    .await
}

#[tokio::test]
async fn one_with_a_key_waits_once() {
    let seen = Seen::new();
    let app = start(&seen).await;
    put_in(&app, "a", 3).await;
    put_in(&app, "a", 1).await;
    put_in(&app, "b", 1).await;
    assert_eq!(stocks(&app).await, ["a 0 f", "b 0 f"]);
    assert_eq!(app.work().await, 2);
    assert_eq!(stocks(&app).await, [""; 0]);
    // It failed: put in again, it keeps to when it is tried again. Given up, it begins anew.
    seen.fails.store(true, SeqCst);
    put_in(&app, "a", 1).await;
    assert_eq!(app.work().await, 1);
    put_in(&app, "a", 1).await;
    assert_eq!(app.work().await, 0, "it waits its minute");
    app.later(SignedDuration::from_mins(2));
    assert_eq!(app.work().await, 1);
    assert_eq!(stocks(&app).await, ["a 2 t"]);
    seen.fails.store(false, SeqCst);
    put_in(&app, "a", 1).await;
    assert_eq!(stocks(&app).await, ["a 0 f"]);
    assert_eq!(app.work().await, 1);
    assert_eq!(stocks(&app).await, [""; 0]);
}

/// What was changed after it looked is not lost: put in while it is done, it is done once more.
#[tokio::test]
async fn one_put_in_while_it_is_done_is_done_once_more() {
    let seen = Seen::new();
    let app = start(&seen).await;
    for fails in [false, true] {
        seen.stock.store(0, SeqCst);
        put_in(&app, "held", 1).await;
        let (queue, cx) = (app.program.queue.clone(), app.context().clone());
        let works = tokio::spawn(async move { queue.work(&cx).await });
        soon("it is taken up", seen.begun()).await;
        put_in(&app, "held", 2).await;
        seen.go.notify_one();
        if fails {
            // The first of these two goes well, the second fails and is not given up at once.
            soon("once more", seen.begun()).await;
            seen.fails.store(true, SeqCst);
            seen.go.notify_one();
            assert_eq!(works.await.unwrap().unwrap(), 2);
            assert_eq!(stocks(&app).await, ["held 1 f"]);
        } else {
            soon("once more", seen.begun()).await;
            seen.go.notify_one();
            assert_eq!(works.await.unwrap().unwrap(), 2);
            assert_eq!(stocks(&app).await, [""; 0]);
        }
        assert_eq!(seen.stock.load(SeqCst), 2);
    }
}

/// Crossed off with what it changed: that is there once, though the program ends right after, and not at all where it failed.
#[tokio::test]
async fn the_last_of_a_task_is_done_with_crossing_it_off() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let there = async || {
        let sql = "SELECT concat_ws(' ', name, key, tries) FROM roka_tasks.task ORDER BY name, key";
        app.sql::<String>(sql, &[]).await
    };
    put_in(&app, "last fine", 1).await;
    assert_eq!(app.work().await, 2, "the last one and the quick one");
    assert_eq!(there().await, [""; 0]);
    app.later(SignedDuration::from_hours(1));
    assert_eq!(app.work().await, 0);

    put_in(&app, "last held", 1).await;
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let works = tokio::spawn(async move { queue.work(&cx).await });
    soon("it is taken up", seen.begun()).await;
    put_in(&app, "last held", 1).await;
    seen.go.notify_one();
    soon("once more", seen.begun()).await;
    seen.go.notify_one();
    works.await.unwrap().unwrap();
    app.work().await;
    assert_eq!(there().await, [""; 0]);

    put_in(&app, "last fails", 1).await;
    assert_eq!(app.work().await, 1);
    assert_eq!(there().await, ["queue.last fails 1"]);
    // What is kept of a try that came to nothing stands in the audit as failed.
    let sql =
        "SELECT outcome FROM roka.audit WHERE action = 'queue.last' AND detail->>'why' = 'a test'";
    assert_eq!(app.sql::<String>(sql, &[]).await, ["failed"]);
}

/// How a round stands: how long until it is due, in minutes, and since when it does not go well.
async fn stands(app: &TestApp) -> (i64, Option<String>) {
    let due: Vec<i64> = app
        .sql(
            "SELECT round(extract(epoch FROM at - $1) / 60)::bigint FROM roka.round WHERE name = 'queue.round'",
            &[&app.now()],
        )
        .await;
    let failed: Vec<Option<String>> = app
        .sql(
            "SELECT failed FROM roka.round WHERE name = 'queue.round'",
            &[],
        )
        .await;
    (due[0], failed[0].clone())
}

#[tokio::test]
async fn a_round_that_fails_is_tried_again_and_seen_until_it_goes_well() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let bad = || async {
        let all = app.program.unattended().await.unwrap();
        let mut whats = all.into_iter().map(|one| one.what);
        whats.any(|what| what == "the round queue.round")
    };
    app.rounds().await;
    assert_eq!(stands(&app).await, (180, None));
    app.later(SignedDuration::from_hours(3));
    seen.fails.store(true, SeqCst);
    for wait in [1, 5, 30, 120] {
        app.rounds().await;
        assert_eq!(stands(&app).await, (wait, Some("not today".to_owned())));
        app.later(SignedDuration::from_mins(wait));
    }
    assert!(bad().await);
    // The next wait would be eight hours; its own next time is before that.
    app.rounds().await;
    assert_eq!(stands(&app).await.0, 180);
    let rows: Vec<i64> = app.sql("SELECT count(*) FROM roka_tasks.task", &[]).await;
    assert_eq!(rows, [0], "however often it fails, there is one row");
    seen.fails.store(false, SeqCst);
    app.later(SignedDuration::from_hours(3));
    app.rounds().await;
    assert_eq!(stands(&app).await, (180, None));
    assert!(!bad().await);
}

/// Two instances look at the same time: one does it. And one that is gone in the middle leaves it to the other, later.
#[tokio::test]
async fn a_round_is_done_by_one_instance() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let twin = app.program.run_rounds();
    let (one, other) = tokio::join!(app.program.run_rounds(), twin);
    one.and(other).unwrap();
    assert_eq!(seen.rounds.load(SeqCst), 1);
    app.later(SignedDuration::from_hours(4));
    let gone = "UPDATE roka.round SET until = $1::timestamptz + interval '16 min', tries = 1, silent = 1 WHERE name = 'queue.round' RETURNING 1";
    app.sql::<i32>(gone, &[&app.now()]).await;
    app.rounds().await;
    assert_eq!(seen.rounds.load(SeqCst), 1, "it is the other's still");
    app.later(SignedDuration::from_mins(17));
    app.rounds().await;
    assert_eq!(seen.rounds.load(SeqCst), 2);
}

/// What a system has done by the clock may last: what Roka does so goes on beside it.
#[tokio::test]
async fn the_rounds_of_a_system_do_not_keep_rokas_waiting() {
    let begun = Arc::new(Semaphore::new(0));
    let lasts = ["a.1", "a.2", "a.3", "a.4"].map(|name| {
        let begun = begun.clone();
        Round::every(Duration::from_hours(3), name, move |_| {
            let begun = begun.clone();
            async move {
                begun.add_permits(1);
                std::future::pending::<Result<()>>().await
            }
        })
    });
    let module = lasts.into_iter().fold(Module::new("a"), Module::round);
    let app = App::new("queue", "0.1.0").module(module);
    let set = [("APP_LISTEN", "127.0.0.1:0"), ("APP_DOES", "rounds")];
    let app = TestApp::start(app, &set).await;
    let others = async {
        begun.acquire_many(4).await.unwrap().forget();
        let went = "SELECT count(*) FROM roka.round WHERE went IS NOT NULL";
        while app.sql::<i64>(went, &[]).await == [0] {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        ended = app.program.serve(std::future::pending()) => ended.unwrap(),
        () = soon("Roka's own", others) => {}
    }
}

#[tokio::test]
async fn one_that_hands_over_ends_what_it_has_in_hand_and_takes_up_nothing_more() {
    let seen = Seen::new();
    let app = start_with(&seen, &[("APP_LISTEN", "127.0.0.1:0"), ("APP_DRAIN", "0s")]).await;
    put_in(&app, "held", 1).await;
    let (hands_over, handed) = tokio::sync::oneshot::channel::<()>();
    let handed = async { handed.await.unwrap() };
    let (served, ()) = tokio::join!(
        app.program.serve_until(std::future::pending(), handed),
        async {
            soon("it is taken up", seen.begun()).await;
            hands_over.send(()).unwrap();
            soon("it is not ready", async {
                while app.anyone().get("/readyz").await.status == 200 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await;
            put_in(&app, "quick", 1).await;
            seen.go.notify_one();
        }
    );
    served.unwrap();
    let left = app.sql::<String>("SELECT name FROM roka_tasks.task", &[]);
    assert_eq!(left.await, ["queue.quick"]);
}

/// Looking again and again leaves nothing behind where there is nothing to do.
#[tokio::test]
async fn what_changes_nothing_is_not_in_the_audit() {
    let app = start(&Seen::new()).await;
    let lines = || {
        app.sql::<i64>(
            "SELECT count(*) FROM roka.audit WHERE account_id IS NULL",
            &[],
        )
    };
    app.rounds().await;
    let before = lines().await;
    for _ in 0..5 {
        app.later(SignedDuration::from_hours(25));
        app.rounds().await;
        app.work().await;
    }
    assert_eq!(lines().await, before);
}

/// What another system knows a piece of work by is the same at every try, and another once it is begun anew for something else: else the
/// other side would take the second for the first, and not do it.
#[tokio::test]
async fn a_run_is_the_same_at_every_try_and_another_when_it_is_begun_anew() {
    let seen = Seen::new();
    let app = start(&seen).await;
    let runs = || std::mem::take(&mut *seen.runs.lock().unwrap());
    // Put in again while it was done.
    put_in(&app, "held", 1).await;
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let works = tokio::spawn(async move { queue.work(&cx).await });
    soon("it is taken up", seen.begun()).await;
    put_in(&app, "held", 1).await;
    seen.go.notify_one();
    soon("once more", seen.begun()).await;
    seen.go.notify_one();
    works.await.unwrap().unwrap();
    let done = runs();
    assert_eq!(done.len(), 2);
    assert_eq!(done[0].0, done[1].0, "it is one line of the queue");
    assert_ne!(done[0].1, done[1].1, "and done for two things");
    // It fails, is given up, and a person has it tried again: that is the same still. Put in again once given up, it is another.
    seen.fails.store(true, SeqCst);
    put_in(&app, "a", 1).await;
    app.work().await;
    app.later(SignedDuration::from_mins(2));
    app.work().await;
    app.context()
        .transaction(
            &Caller::system("test"),
            &Action::new("test.retry"),
            |tx| async move {
                let queue = tx.shared::<roka::tasks::Queue>()?;
                queue.resolve_all(&tx, "queue.stock", true, "test").await
            },
        )
        .await
        .unwrap();
    app.work().await;
    app.later(SignedDuration::from_mins(2));
    app.work().await;
    put_in(&app, "a", 1).await;
    app.work().await;
    let done: Vec<_> = runs().into_iter().map(|(_, run)| run).collect();
    assert_eq!(done.len(), 5);
    assert!(done[..4].iter().all(|run| *run == done[0]), "{done:?}");
    assert_ne!(done[3], done[4]);
}

#[derive(Deserialize, Schema)]
struct Them {
    all: Vec<String>,
}
async fn puts_in_these(tx: Tx, Json(them): Json<Them>) -> Result<()> {
    for of in them.all {
        tx.enqueue(Stock { of })?;
    }
    Ok(())
}

/// Two who put in the same ones, the one the other way round, do not stand in each other's way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_put_in_the_other_way_round_blocks_nobody() {
    let app = TestApp::start(
        App::new("queue", "0.1.0")
            .module(
                Module::new("queue")
                    .routes([post("/api/puts-in-these", SIGNED_IN, puts_in_these)])
                    .task::<Stock>(),
            )
            .share(Went(Seen::new())),
        &[],
    )
    .await;
    let ann = app.admin().await;
    let mut all = tokio::task::JoinSet::new();
    for nth in 0..4 {
        let mut of: Vec<String> = (0..12).map(|n| format!("s{n}")).collect();
        if nth % 2 == 1 {
            of.reverse();
        }
        let ann = ann.clone();
        all.spawn(async move {
            for _ in 0..15 {
                ann.post("/api/puts-in-these", json!({"all": of}))
                    .await
                    .ok();
            }
        });
    }
    let begun = std::time::Instant::now();
    while let Some(done) = all.join_next().await {
        done.unwrap();
    }
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "{:?}",
        begun.elapsed()
    );
    let deadlocks: Vec<i64> = app
        .sql(
            "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()",
            &[],
        )
        .await;
    assert_eq!(deadlocks, [0]);
    assert_eq!(stocks(&app).await.len(), 12);
}
