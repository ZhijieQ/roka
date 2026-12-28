//! Work put in as one: how far it is, to stop it, what is done after it; and what holds for a kind of work over all instances.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

use roka::{
    prelude::*,
    tasks::{About, Batch, Job, Lane, Pace, Places, Task},
};
use roka_testing::{SignedDuration, TestApp, Value, json};
use tokio::sync::{Notify, watch};

#[derive(Default)]
struct Kept {
    fails: AtomicBool,
    /// What the one after the batch was told: how many went well, failed, were dropped.
    after: Mutex<Vec<(i64, i64, i64)>>,
    steps: AtomicUsize,
    begun: Notify,
    go: Notify,
    at_once: AtomicUsize,
    most: AtomicUsize,
    done: AtomicUsize,
}
struct Seen(Arc<Kept>);
fn seen(job: &Job) -> Result<Arc<Kept>> {
    Ok(job.shared::<Seen>()?.0.clone())
}

/// One of many; the one of `bad` may fail.
#[derive(Serialize, Deserialize)]
struct Letter {
    to: String,
}
impl Task for Letter {
    const NAME: &'static str = "batches.letter";
    const AGAIN: &'static [Duration] = &[];
    async fn run(self, job: Job) -> Result<()> {
        let fails = self.to == "bad" && seen(&job)?.fails.load(SeqCst);
        check(!fails, "no_such_address")
    }
}

/// A long one, in steps, each let go by the test.
#[derive(Serialize, Deserialize)]
struct Long {}
impl Task for Long {
    const NAME: &'static str = "batches.long";
    async fn run(self, job: Job) -> Result<()> {
        let seen = seen(&job)?;
        for nth in 1..=3 {
            seen.begun.notify_one();
            seen.go.notified().await;
            job.step(nth, 3, &nth).await?;
            seen.steps.fetch_add(1, SeqCst);
        }
        Ok(())
    }
}

/// What is done after all of it.
#[derive(Serialize, Deserialize)]
struct After {}
impl Task for After {
    const NAME: &'static str = "batches.after";
    async fn run(self, job: Job) -> Result<()> {
        let of = job.follows().await?.unwrap();
        let went = (of.done, of.failed, of.dropped);
        seen(&job)?.after.lock().unwrap().push(went);
        let what = About {
            kind: "file",
            id: of.id.uuid(),
        };
        job.finish(|tx| {
            let job = job.clone();
            async move { job.gives(&tx, what).await }
        })
        .await
    }
}

/// No more than two of these at once, wherever they are done.
#[derive(Serialize, Deserialize)]
struct Narrow {}
impl Task for Narrow {
    const NAME: &'static str = "batches.narrow";
    const IN_ALL: Option<usize> = Some(2);
    async fn run(self, job: Job) -> Result<()> {
        let seen = seen(&job)?;
        let now = seen.at_once.fetch_add(1, SeqCst) + 1;
        seen.most.fetch_max(now, SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        seen.at_once.fetch_sub(1, SeqCst);
        seen.done.fetch_add(1, SeqCst);
        Ok(())
    }
}

/// Forty of these a minute.
#[derive(Serialize, Deserialize)]
struct Paced {}
impl Task for Paced {
    const NAME: &'static str = "batches.paced";
    const PACE: Option<Pace> = Some(Pace::a_minute(40));
    async fn run(self, _job: Job) -> Result<()> {
        Ok(())
    }
}

/// Done once for whoever puts it in: of no batch.
#[derive(Serialize, Deserialize)]
struct Known {}
impl Task for Known {
    const NAME: &'static str = "batches.known";
    fn key(&self) -> Option<String> {
        Some("it".to_owned())
    }
    async fn run(self, _job: Job) -> Result<()> {
        Ok(())
    }
}

#[derive(Deserialize, Schema)]
struct Letters {
    to: Vec<String>,
}
#[derive(Serialize, Schema)]
struct PutIn {
    batch: Id<Batch>,
}

async fn letters(tx: Tx, Json(all): Json<Letters>) -> Result<Json<PutIn>> {
    let letters = all.to.into_iter().map(|to| Letter { to });
    let batch = tx.batch("batches.letters").then(&After {})?;
    let batch = batch.enqueue(letters)?;
    Ok(Json(PutIn { batch }))
}
async fn long(tx: Tx) -> Result<Json<PutIn>> {
    let batch = tx
        .batch("batches.long")
        .then(&After {})?
        .enqueue([Long {}, Long {}])?;
    Ok(Json(PutIn { batch }))
}

#[derive(Deserialize, Schema)]
struct Many {
    which: String,
    n: usize,
}
async fn many(tx: Tx, Json(many): Json<Many>) -> Result<()> {
    for _ in 0..many.n {
        match many.which.as_str() {
            "narrow" => tx.enqueue(Narrow {})?,
            "paced" => tx.enqueue(Paced {})?,
            _ => drop(tx.batch("batches.known").enqueue([Known {}])?),
        }
    }
    Ok(())
}

fn made(kept: &Arc<Kept>) -> App {
    let module = Module::new("batches")
        .routes([
            post("/api/letters", SIGNED_IN, letters),
            post("/api/long", SIGNED_IN, long),
            post("/api/many", SIGNED_IN, many),
        ])
        .task::<Letter>()
        .task::<Long>()
        .task::<After>()
        .task::<Narrow>()
        .task::<Paced>()
        .task::<Known>();
    App::new("batches", "0.1.0")
        .module(module)
        .share(Seen(kept.clone()))
}

fn counts(of: &Value) -> [i64; 5] {
    ["total", "done", "failed", "dropped", "doing"].map(|name| of[name].as_i64().unwrap())
}

#[tokio::test]
async fn how_far_it_is_is_seen_and_what_comes_after_is_done_once() {
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    kept.fails.store(true, SeqCst);
    let to = json!({"to": ["a", "b", "bad", "c"]});
    let put = ann.post("/api/letters", to).await.ok();
    let at = format!("/api/batches/{}", put["batch"].as_str().unwrap());
    let of = ann.get(&at).await.ok();
    assert_eq!(
        (of["name"].as_str(), counts(&of)),
        (Some("batches.letters"), [4, 0, 0, 0, 0])
    );
    assert_eq!(app.work().await, 5, "the four, and the one after them");
    let of = ann.get(&at).await.ok();
    assert_eq!(counts(&of), [4, 3, 1, 0, 0]);
    assert!(!of["ended"].is_null());
    assert_eq!(of["gives_id"], of["id"]);
    assert_eq!(*kept.after.lock().unwrap(), [(3, 1, 0)]);
    // One that a person has tried again goes well: what comes after is not done anew.
    kept.fails.store(false, SeqCst);
    let ids: Vec<i64> = app.sql("SELECT id FROM roka_tasks.task", &[]).await;
    let why = json!({"why": "the address is right now"});
    ann.post(&format!("/api/tasks/{}/retry", ids[0]), why)
        .await
        .ok();
    assert_eq!(app.work().await, 1);
    assert_eq!(counts(&ann.get(&at).await.ok()), [4, 4, 0, 0, 0]);
    let mine = ann.get("/api/batches").await.ok();
    assert_eq!(mine["data"].as_array().unwrap().len(), 1);
    // Of nobody else.
    let bob = app.person("bob").await;
    bob.get(&at).await.refused(404, "not_found");
    bob.post(&format!("{at}/cancel"), json!({}))
        .await
        .refused(404, "not_found");
    assert_eq!(bob.get("/api/batches").await.ok()["data"], json!([]));
}

/// Whoever has his open sees another come, get on and be stopped, without asking again; so does whoever has one of them open.
#[tokio::test]
async fn how_far_it_is_comes_by_itself() {
    const WAITS: Duration = Duration::from_secs(5);
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    let mut his = ann.live("/api/batches").await;
    assert_eq!(his.next(WAITS).await.unwrap()["data"], json!([]));
    let put = ann.post("/api/letters", json!({"to": ["a", "b"]})).await;
    let at = format!("/api/batches/{}", put.ok()["batch"].as_str().unwrap());
    assert_eq!(
        counts(&his.next(WAITS).await.unwrap()["data"][0]),
        [2, 0, 0, 0, 0]
    );
    let mut one = ann.live(&at).await;
    assert_eq!(counts(&one.next(WAITS).await.unwrap()), [2, 0, 0, 0, 0]);
    ann.post(&format!("{at}/cancel"), json!({})).await.ok();
    assert_eq!(
        counts(&his.next(WAITS).await.unwrap()["data"][0]),
        [2, 0, 0, 2, 0]
    );
    assert_eq!(counts(&one.next(WAITS).await.unwrap()), [2, 0, 0, 2, 0]);
}

/// One given up and then let go of is no more to be done; one of none is over at once.
#[tokio::test]
async fn what_is_let_go_of_and_what_was_none() {
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    kept.fails.store(true, SeqCst);
    let put = ann.post("/api/letters", json!({"to": ["bad"]})).await.ok();
    let at = format!("/api/batches/{}", put["batch"].as_str().unwrap());
    app.work().await;
    let queue = app.program.queue.clone();
    let queue = &queue;
    let (who, action) = (Caller::system("test"), Action::new("tasks.drop"));
    let drops = |tx: Tx| async move { queue.resolve_all(&tx, Letter::NAME, false, "a test").await };
    let gone = app.context().transaction(&who, &action, drops).await;
    assert_eq!(gone.unwrap(), 1);
    assert_eq!(counts(&ann.get(&at).await.ok()), [1, 0, 0, 1, 0]);

    let put = ann.post("/api/letters", json!({"to": []})).await.ok();
    let at = format!("/api/batches/{}", put["batch"].as_str().unwrap());
    assert!(!ann.get(&at).await.ok()["ended"].is_null());
    app.work().await;
    assert_eq!(*kept.after.lock().unwrap(), [(0, 1, 0), (0, 0, 0)]);
    let known = json!({"which": "known", "n": 1});
    assert_eq!(
        ann.post("/api/many", known).await.status,
        500,
        "one with a key is of no batch"
    );
}

#[tokio::test]
async fn one_that_is_cancelled_ends_at_its_next_step() {
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    let put = ann.post("/api/long", json!({})).await.ok();
    let at = format!("/api/batches/{}", put["batch"].as_str().unwrap());
    let (queue, cx) = (app.program.queue.clone(), app.context().clone());
    let works = tokio::spawn(async move { queue.work(&cx).await }); // one after the other
    kept.begun.notified().await;
    kept.go.notify_one();
    kept.begun.notified().await;
    let of = ann.get(&at).await.ok();
    assert_eq!(counts(&of), [2, 0, 0, 0, 1]);
    assert_eq!((&of["steps_done"], &of["steps"]), (&json!(1), &json!(3)));
    ann.post(&format!("{at}/cancel"), json!({})).await.ok();
    let of = ann.get(&at).await.ok();
    assert_eq!(counts(&of), [2, 0, 0, 1, 1], "the other had not begun");
    assert!(of["ended"].is_null());
    kept.go.notify_one();
    works.await.unwrap().unwrap();
    let of = ann.get(&at).await.ok();
    assert_eq!(counts(&of), [2, 0, 0, 2, 0]);
    assert!(!of["ended"].is_null() && !of["cancelled_at"].is_null());
    assert_eq!(
        kept.steps.load(SeqCst),
        1,
        "the second step was not taken for done"
    );
    assert!(
        kept.after.lock().unwrap().is_empty(),
        "nothing comes after it"
    );
}

/// A migration changes what waits, what was given up and what comes after a batch, where a task is given something else or has another name.
#[tokio::test]
async fn what_waits_is_changed_by_a_migration() {
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    kept.fails.store(true, SeqCst);
    ann.post("/api/letters", json!({"to": ["bad"]})).await.ok();
    assert_eq!(app.work().await, 2, "it, and the one after it");
    ann.post("/api/letters", json!({"to": ["old"]})).await.ok();

    let n = async |sql: &str| app.sql::<i64>(sql, &[]).await[0];
    let old = "SELECT roka_tasks.rename_task('batches.letter', 'batches.gone')";
    assert_eq!(n(old).await, 2);
    assert_eq!(app.work().await, 0, "nobody knows that one");
    let new = "SELECT roka_tasks.rename_task('batches.gone', 'batches.letter')";
    assert_eq!(n(new).await, 2);
    let to = r#"SELECT roka_tasks.alter_input('batches.letter', $$ jsonb_build_object('to', 'no ' || (input->>'to')) $$)"#;
    assert_eq!(n(to).await, 2);
    let after = r#"SELECT roka_tasks.alter_input('batches.after', $$ input || '{"copies": 1}' $$)"#;
    assert_eq!(n(after).await, 1);

    let sql = "SELECT input->>'to' FROM roka_tasks.task ORDER BY id";
    assert_eq!(app.sql::<String>(sql, &[]).await, ["no bad", "no old"]);
    let ids: Vec<i64> = app
        .sql("SELECT id FROM roka_tasks.task WHERE stopped", &[])
        .await;
    let why = json!({"why": "the address is right now"});
    let retry = format!("/api/tasks/{}/retry", ids[0]);
    ann.post(&retry, why).await.ok();
    assert_eq!(app.work().await, 3);
    assert_eq!(*kept.after.lock().unwrap(), [(0, 1, 0), (1, 0, 0)]);
}

/// The program that did the last one ended before it looked: a minute later it is seen to.
#[tokio::test]
async fn one_whose_end_nobody_saw_ends_all_the_same() {
    let kept = Arc::new(Kept::default());
    let app = TestApp::start(made(&kept), &[]).await;
    let ann = app.admin().await;
    app.rounds().await;
    ann.post("/api/letters", json!({"to": ["a"]})).await.ok();
    app.sql::<i64>("DELETE FROM roka_tasks.task RETURNING id", &[])
        .await;
    assert_eq!(app.work().await, 0);
    app.later(SignedDuration::from_mins(2));
    app.rounds().await;
    assert_eq!(app.work().await, 1);
    assert_eq!(*kept.after.lock().unwrap(), [(1, 0, 0)]);
    app.later(SignedDuration::from_hours(8 * 24));
    app.rounds().await;
    let left: Vec<i64> = app.sql("SELECT count(*) FROM roka_tasks.batch", &[]).await;
    assert_eq!(left, [0]);
}

#[tokio::test]
async fn a_kind_that_waits_is_left_alone_until_it_goes_on() {
    let app = TestApp::start(made(&Arc::default()), &[]).await;
    let ann = app.admin().await;
    let why = json!({"why": "the printer burns"});
    let kind = "/api/tasks/kinds/batches.letter";
    ann.post(&format!("{kind}/pause"), why.clone()).await.ok();
    ann.post("/api/tasks/kinds/none/pause", why.clone())
        .await
        .refused(404, "not_found");
    ann.post("/api/letters", json!({"to": ["a", "b"]}))
        .await
        .ok();
    ann.post("/api/many", json!({"which": "paced", "n": 1}))
        .await
        .ok();
    assert_eq!(app.work().await, 1, "the others go on");
    let stands = async || {
        let all = ann.get("/api/tasks/kinds").await.ok();
        let all = all["data"].as_array().unwrap().clone();
        all.into_iter()
            .find(|one| one["name"] == Letter::NAME)
            .unwrap()
    };
    let one = stands().await;
    assert_eq!(
        (&one["due"], &one["paused_why"]),
        (&json!(2), &json!("the printer burns"))
    );
    app.later(SignedDuration::from_mins(20));
    app.rounds().await;
    assert_eq!(
        app.program.unattended().await.unwrap(),
        [],
        "a person has it wait"
    );
    let ann = app.admin().await;
    ann.post(&format!("{kind}/resume"), why).await.ok();
    assert_eq!(app.work().await, 3);
}

/// Two instances, each with places for four: together never more than two.
#[tokio::test(flavor = "multi_thread")]
async fn no_more_at_once_than_may_be_over_all_instances() {
    let kept = Arc::new(Kept::default());
    let one = TestApp::start(made(&kept), &[]).await;
    let two = one.again(made(&kept), &[]).await;
    let ann = one.admin().await;
    ann.post("/api/many", json!({"which": "narrow", "n": 40}))
        .await
        .ok();
    let (_stop, stops) = watch::channel(false);
    let (_given, places) = watch::channel(Places::of([(Lane::Io, 4)]));
    for app in [&one, &two] {
        app.program.spawn_events();
        let (queue, cx, stops, places) = (
            app.program.queue.clone(),
            app.context().clone(),
            stops.clone(),
            places.clone(),
        );
        tokio::spawn(async move { queue.run(&cx, &places, &stops).await });
    }
    let all = async {
        while kept.done.load(SeqCst) < 40 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), all)
        .await
        .unwrap();
    assert_eq!(kept.most.load(SeqCst), 2);
}

/// Forty a minute: three at once, then one after the other; and in no minute more, wherever it is laid.
#[tokio::test]
async fn no_more_in_a_while_than_may_be() {
    let app = TestApp::start(made(&Arc::default()), &[]).await;
    let ann = app.admin().await;
    ann.post("/api/many", json!({"which": "paced", "n": 100}))
        .await
        .ok();
    let mut begun = Vec::new();
    for second in 0..150 {
        begun.extend(std::iter::repeat_n(second, app.work().await));
        app.later(SignedDuration::from_secs(1));
    }
    assert_eq!(
        begun.len(),
        97,
        "forty a minute, less what the limit keeps apart"
    );
    assert_eq!(begun[..4], [0, 0, 0, 2]);
    for from in 0..150 {
        let in_it = begun
            .iter()
            .filter(|at| (from..from + 60).contains(*at))
            .count();
        assert!(in_it <= 40, "{in_it} in the minute from {from}");
    }
    assert_eq!(
        app.program.unattended().await.unwrap(),
        [],
        "what waits for its turn is not late"
    );
}
