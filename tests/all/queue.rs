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
    core::Context,
    prelude::*,
    tasks::{Job, Lane, Task},
};
use roka_testing::{SignedDuration, TestApp, json};
use tokio::sync::{Notify, Semaphore, watch};

/// How it goes in one test: what is done waits to be let go, and is counted.
struct Seen {
    slow: AtomicU32,
    begun: Semaphore,
    go: Notify,
    quick: Notify,
    stock: AtomicU32,
    fails: AtomicBool,
    rounds: AtomicU32,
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
        if self.of == "held" {
            seen.begun.add_permits(1);
            seen.go.notified().await;
        }
        if seen.fails.load(SeqCst) {
            return Err(std::io::Error::other("not today").into());
        }
        Ok(())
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
            of => tx.enqueue(Stock { of: of.to_owned() })?,
        }
    }
    Ok(())
}

async fn start(seen: &Arc<Seen>) -> TestApp {
    let (round, seen) = (seen.clone(), seen.clone());
    let module = Module::new("queue")
        .routes([post("/api/puts-in", SIGNED_IN, puts_in)])
        .task::<Slow>()
        .task::<Quick>()
        .task::<Stock>()
        .every(Duration::from_hours(3), "queue.round", move |_: Context| {
            let seen = round.clone();
            async move {
                seen.rounds.fetch_add(1, SeqCst);
                if seen.fails.load(SeqCst) {
                    return Err(std::io::Error::other("not today").into());
                }
                Ok(())
            }
        });
    let app = App::new("queue", "0.1.0").module(module).share(Went(seen));
    TestApp::start(app, &[]).await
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
    let runs = tokio::spawn(async move { queue.run(&cx, &[(Lane::Io, 4)], &stops).await });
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
            "SELECT count(*) FROM roka_tasks.task WHERE doing AND name = 'queue.slow'",
            &[],
        )
        .await;
    assert_eq!(doing, [3], "no more is taken than there is a place for");
    drop(stop);
    runs.abort();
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
