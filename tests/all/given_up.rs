//! Work that comes to nothing comes to an end: it waits for a person, whatever went wrong, and holds up nothing else. And what
//! nobody does is seen.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use roka::{
    prelude::*,
    streams::{Kept, Message, Streams},
    tasks::{Failed, Job, No, Side, Task, Twice},
};
use roka_testing::{Answer, SignedDuration, TestApp, Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

/// Refused, and what it does then goes wrong too.
#[derive(Serialize, Deserialize)]
struct Sore {
    n: i32,
}
impl Task for Sore {
    const NAME: &'static str = "ends.sore";
    async fn run(self, _: Job) -> Result<()> {
        Err(refuse("sore"))
    }
    async fn gave_up(self, tx: Tx) -> Result<()> {
        tx.execute("SELECT 1 / 0", &[]).await.map(drop)
    }
}

/// What a piece of work can be about.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Crate {
    id: Id<Crate>,
}
impl Resource for Crate {
    const NAME: &'static str = "crate";
    const TABLE: &'static str = "ends.crate";
    fn visible() -> Rule<Self> {
        nobody()
    }
}

/// Goes wrong once.
#[derive(Serialize, Deserialize)]
struct Once {}
impl Task for Once {
    const NAME: &'static str = "ends.once";
    const AGAIN: &'static [Duration] = &[];
    fn about(&self) -> Option<About> {
        Some(About::of(Id::<Crate>::new(Uuid::nil())))
    }
    async fn run(self, _: Job) -> Result<()> {
        Err(std::io::Error::other("not today").into())
    }
}

/// Never ends by itself: its program is gone before it does.
#[derive(Serialize, Deserialize)]
struct Ends {}
static BEGUN: Notify = Notify::const_new();
impl Task for Ends {
    const NAME: &'static str = "ends.program";
    async fn run(self, _: Job) -> Result<()> {
        BEGUN.notify_one();
        std::future::pending().await
    }
}

/// Calls another side.
#[derive(Serialize, Deserialize)]
struct Calls {}
struct Bank(Side);
impl Task for Calls {
    const NAME: &'static str = "ends.calls";
    const AGAIN: &'static [Duration] = &[Duration::from_mins(1)];
    async fn run(self, job: Job) -> Result<()> {
        let bank: Arc<Bank> = job.shared()?;
        job.call(&bank.0, Twice::InIt, || async {
            Err::<(), _>(No::Unknown(std::io::Error::other("503").into()))
        })
        .await
    }
}

async fn puts_in(tx: Tx, Json(which): Json<String>) -> Result<()> {
    match which.as_str() {
        "sore" => tx.enqueue(Sore { n: 1 }),
        "once" => tx.enqueue(Once {}),
        "calls" => tx.enqueue(Calls {}),
        _ => tx.enqueue(Ends {}),
    }
}

fn app() -> App {
    let module = Module::new("ends")
        .routes([post("/api/puts-in", SIGNED_IN, puts_in)])
        .task::<Sore>()
        .task::<Once>()
        .task::<Calls>()
        .task::<Ends>();
    App::new("ends", "0.1.0").module(module)
}

/// Puts one in and does nothing of it yet.
async fn with(app: App, which: &str) -> TestApp {
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    app.admin()
        .await
        .post("/api/puts-in", json!(which))
        .await
        .ok();
    app
}

/// Kind and why, of what waits for a person.
async fn waits(app: &TestApp) -> Vec<(String, String)> {
    let all = stopped(app).await;
    all.into_iter().map(|one| (one.name, one.failed)).collect()
}

async fn stopped(app: &TestApp) -> Vec<roka::tasks::Stopped> {
    let (who, looks) = (Caller::system("a test"), Action::new("test.look"));
    let db = Reader::begin(app.context(), who, looks).await.unwrap();
    app.program.queue.stopped(&db).await.unwrap()
}

/// Somebody who may has it tried again (`retry`) or let go (`drop`).
async fn resolve(app: &TestApp, id: i64, what: &str, why: &str) -> Answer {
    let ann = app.admin().await;
    ann.post(&format!("/api/tasks/{id}/{what}"), json!({"why": why}))
        .await
}

/// Does what is due, and as often again as something put off comes due within a week.
async fn a_week(app: &TestApp) {
    for _ in 0..24 * 7 {
        app.work().await;
        app.later(SignedDuration::from_hours(1));
    }
}

#[tokio::test]
async fn one_whose_giving_up_goes_wrong_is_given_up_all_the_same() {
    let app = with(app(), "sore").await;
    assert_eq!(app.work().await, 1);
    a_week(&app).await;
    let [(name, why)] = &waits(&app).await[..] else {
        panic!("it does not wait for a person")
    };
    assert_eq!(name, Sore::NAME);
    assert!(
        why.contains("sore") && why.contains("division by zero"),
        "{why}"
    );
}

#[tokio::test]
async fn one_whose_input_cannot_be_read_comes_to_an_end() {
    let app = TestApp::start(app(), &[]).await;
    app.sql::<i32>(
        "INSERT INTO roka_tasks.task (name, input, cause, at) VALUES ('ends.sore', '{\"n\": \"many\"}', 'test', $1) RETURNING 1",
        &[&app.now()],
    )
    .await;
    a_week(&app).await;
    let [(_, why)] = &waits(&app).await[..] else {
        panic!("it does not wait for a person")
    };
    assert!(why.contains("its input cannot be read"), "{why}");
}

#[tokio::test]
async fn one_that_ends_the_program_is_not_taken_up_for_ever() {
    let app = with(app(), "ends").await;
    for _ in 0..3 {
        // The program is gone in the middle of it.
        tokio::select! {
            _ = app.work() => panic!("it does not end"),
            () = BEGUN.notified() => {}
        }
        app.later(SignedDuration::from_mins(3));
    }
    assert_eq!(app.work().await, 1);
    let [(_, why)] = &waits(&app).await[..] else {
        panic!("it does not wait for a person")
    };
    assert!(why.contains("the program ended 3 times"), "{why}");
}

/// What did not go well and is tried again by itself is seen before it is given up: since when, how often, and when next; it can
/// be tried at once, but not let go while it still may be done.
#[tokio::test]
async fn what_is_tried_again_by_itself_is_seen_and_can_be_tried_at_once() {
    let bank = Bank(Side::new("bank", Duration::from_secs(1)));
    let failing = Module::new("ends").round(Round::every(
        Duration::from_hours(1),
        "ends.round",
        |_| async { Err(std::io::Error::other("no paper").into()) },
    ));
    let app = with(app().module(failing).share(bank), "calls").await;
    let ann = app.admin().await;
    let seen = || async { ann.get("/api/tasks/failing").await.ok()["data"].clone() };
    assert_eq!(seen().await, json!([]), "it was not tried yet");
    let since = app.now().to_string();
    app.work().await;
    app.rounds().await;
    let all = seen().await;
    let [round, task] = &all.as_array().unwrap()[..] else {
        panic!("not both are seen: {all}")
    };
    assert_eq!(
        (&round["name"], &round["failed"], round.get("id")),
        (&json!("ends.round"), &json!("no paper"), None)
    );
    assert_eq!(
        (&task["name"], &task["tries"], &task["since"]),
        (&json!("ends.calls"), &json!(1), &json!(since))
    );
    assert!(task["failed"].as_str().unwrap().contains("503"), "{task}");
    // Whose fault it is is told apart from what the program itself did wrong.
    assert_eq!(
        (task.get("away"), round.get("away")),
        (Some(&json!("bank")), None)
    );
    assert!(task["next"].as_str().unwrap() > since.as_str(), "{task}");
    assert_eq!(waits(&app).await, [], "it does not wait for a person");
    let id = task["id"].as_i64().unwrap();
    resolve(&app, id, "drop", "no")
        .await
        .refused(404, "not_found");
    resolve(&app, id, "retry", "it is up again").await.ok();
    assert_eq!(app.work().await, 1, "it is done at once");
    // Several at once: one that is there no more is passed over.
    let these = json!({"ids": [id, id + 1000], "why": "all of them"});
    let done = ann.post("/api/tasks/retry", these).await.ok();
    assert_eq!(done["retried"], 1);
    let said: Vec<String> = app
        .sql(
            "SELECT concat_ws(' ', detail->'tasks', detail->'names') FROM roka.audit WHERE action = 'tasks.retry_these'",
            &[],
        )
        .await;
    assert_eq!(
        said,
        [format!("[{id}] [\"{}\"]", task["name"].as_str().unwrap())],
        "only those that were there"
    );
    assert_eq!(app.work().await, 1);
    let again = seen().await[1].clone();
    assert_eq!(
        (&again["tries"], &again["since"]),
        (&json!(1), &json!(since)),
        "it has gone wrong since the first time"
    );
    app.later(SignedDuration::from_mins(5));
    app.work().await;
    assert_eq!(seen().await.as_array().unwrap().len(), 1, "it is given up");
    let stopped = ann.get("/api/tasks/stopped").await.ok();
    assert_eq!(stopped["data"][0]["away"], "bank");
    assert_eq!(waits(&app).await.len(), 1);
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/tasks/failing")
        .await
        .refused(403, "not_allowed");
}

/// Whoever looks after the work hears of what waits for him when it does and when it does no more, and of nothing else.
#[tokio::test]
async fn what_waits_for_a_person_is_told_when_it_does_and_when_it_does_no_more() {
    let app = with(app(), "once").await;
    let ann = app.admin().await;
    app.hears(&app).await;
    let (soon, never) = (Duration::from_secs(5), Duration::from_secs(3));
    let mut open = ann.live("/api/glances?names=tasks.unwell").await;
    let mut page = ann.live("/api/tasks/stopped").await;
    let seen = |all: Value| all["glances"]["tasks.unwell"]["value"].clone();
    let none = json!({"stopped": [], "failing": []});
    assert_eq!(seen(open.next(soon).await.unwrap()), none);
    assert_eq!(page.next(soon).await.unwrap()["data"], json!([]));
    app.work().await;
    let one = seen(open.next(soon).await.unwrap())["stopped"][0].clone();
    assert_eq!(
        (&one["name"], &one["kind"]),
        (&json!("ends.once"), &json!("crate"))
    );
    let its = page.next(soon).await.unwrap()["data"][0].clone();
    assert_eq!(its["id"], one["id"]);
    let id = one["id"].as_i64().unwrap();
    resolve(&app, id, "drop", "not needed").await.ok();
    assert_eq!(seen(open.next(soon).await.unwrap()), none);
    assert_eq!(page.next(soon).await.unwrap()["data"], json!([]));

    // One that goes wrong and is tried again by itself wakes nobody.
    ann.post("/api/puts-in", json!("calls")).await.ok();
    app.work().await;
    assert_eq!(open.next(never).await, None);
    let bob = app.sign_up("bob@example.com").await;
    let no = bob.get("/api/glances?names=tasks.unwell").await.ok();
    assert_eq!(no["glances"]["tasks.unwell"]["code"], "not_allowed");
}

/// What is tried again by itself waits for a person only from half an hour on.
#[tokio::test]
async fn what_has_long_not_gone_well_waits_for_a_person() {
    let app = with(app(), "calls").await;
    app.work().await;
    let ann = app.admin().await;
    let seen = async || {
        let all = ann.get("/api/glances?names=tasks.unwell").await.ok();
        all["glances"]["tasks.unwell"]["value"].clone()
    };
    app.sql::<i32>(
        "UPDATE roka_tasks.task SET at = $1 RETURNING 1",
        &[&(app.now() + SignedDuration::from_hours(2))],
    )
    .await;
    app.later(SignedDuration::from_mins(29));
    assert_eq!(seen().await["failing"], json!([]));
    app.later(SignedDuration::from_mins(2));
    assert_eq!(seen().await["failing"][0]["name"], "ends.calls");
    // It comes to an end: who has it open hears of it.
    app.hears(&app).await;
    let mut open = ann.live("/api/glances?names=tasks.unwell").await;
    let soon = Duration::from_secs(5);
    open.next(soon).await.unwrap();
    app.later(SignedDuration::from_hours(2));
    app.work().await;
    let next = open.next(soon).await.unwrap()["glances"]["tasks.unwell"]["value"].clone();
    assert_eq!(next["failing"], json!([]));
    assert_eq!(next["stopped"][0]["name"], "ends.calls");
}

/// What refused one is given as an answer of the interface gives it, for a page to say it.
#[tokio::test]
async fn what_refused_one_given_up_is_told_by_its_code() {
    let app = with(app(), "sore").await;
    app.work().await;
    let all = app.admin().await.get("/api/tasks/stopped").await.ok();
    assert_eq!(
        all["data"][0]["refusal"],
        json!({"status": 422, "code": "sore"})
    );
}

/// The audit says of one given up that it failed, which it is found by, and has who had it tried again.
#[tokio::test]
async fn one_given_up_failed_and_is_tried_again_by_somebody() {
    let app = with(app(), "once").await;
    app.work().await;
    let failed: Vec<Value> = app
        .sql(
            "SELECT jsonb_build_object('outcome', outcome, 'why', detail->'why') FROM roka.audit WHERE action = 'ends.once'",
            &[],
        )
        .await;
    assert_eq!(failed, [json!({"outcome": "failed", "why": "not today"})]);
    let ann = app.admin().await;
    let all = ann.get("/api/tasks/stopped").await.ok();
    let [one] = &all["data"].as_array().unwrap()[..] else {
        panic!("not one waits for a person: {all}")
    };
    assert_eq!(
        (&one["name"], &one["failed"]),
        (&json!("ends.once"), &json!("not today"))
    );
    assert!(one.get("input").is_none(), "what it was given is not shown");
    // But which record it is about, where the page goes from it.
    assert_eq!(
        (&one["kind"], &one["record_id"]),
        (&json!("crate"), &json!(Uuid::nil()))
    );
    let id = one["id"].as_i64().unwrap();
    resolve(&app, id, "retry", "mended").await.ok();
    resolve(&app, id, "retry", "twice")
        .await
        .refused(404, "not_found");
    assert_eq!(app.work().await, 1, "it is done at once");
    resolve(&app, id, "drop", "enough").await.ok();
    assert_eq!(waits(&app).await, []);
    let said: Vec<String> = app
        .sql(
            "SELECT concat_ws(' ', action, detail->>'name', detail->>'why', account_id IS NOT NULL) FROM roka.audit WHERE action LIKE 'tasks.%' AND outcome = 'done' ORDER BY id",
            &[],
        )
        .await;
    assert_eq!(
        said,
        [
            "tasks.retry ends.once mended t",
            "tasks.drop ends.once enough t"
        ]
    );
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/tasks/stopped")
        .await
        .refused(403, "not_allowed");
    let why = json!({"why": "mine"});
    bob.post(&format!("/api/tasks/{id}/drop"), why)
        .await
        .refused(403, "not_allowed");
}

/// What the other side being down left behind is seen to in one go, by the name of its kind.
#[tokio::test]
async fn all_of_a_kind_are_tried_again_at_once() {
    let app = with(app(), "once").await;
    let ann = app.admin().await;
    for which in ["once", "sore"] {
        ann.post("/api/puts-in", json!(which)).await.ok();
    }
    app.work().await;
    assert_eq!(waits(&app).await.len(), 3);
    let (cx, queue) = (app.context(), &app.program.queue);
    let (caller, action) = (Caller::system("bea"), Action::new("tasks.retry"));
    let all = |name: &'static str| {
        cx.transaction(&caller, &action, move |tx| async move {
            queue.resolve_all(&tx, name, true, "it is up again").await
        })
    };
    assert_eq!(all(Once::NAME).await.unwrap(), 2);
    assert_eq!(all("ends.nothing").await.unwrap(), 0);
    let [(name, _)] = &waits(&app).await[..] else {
        panic!("the other kind is let be")
    };
    assert_eq!(name, Sore::NAME);
    assert_eq!(app.work().await, 2, "they are done at once");
}

/// Not called is not tried: while the other side is down no try is used up, and nobody has to see to it.
#[tokio::test]
async fn while_the_other_side_is_down_no_try_is_used_up() {
    let bank = Bank(Side::new("bank", Duration::from_secs(1)));
    let app = with(app().share(bank), "calls").await;
    let bank: Arc<Bank> = app.context().shared().unwrap();
    // Down for so long that it is not called.
    let down = || {
        bank.0
            .call(None, || async { Err::<(), _>(No::Unknown(())) })
    };
    while !matches!(down().await, Err(Failed::Shut)) {}
    for _ in 0..5 {
        app.work().await;
        app.later(SignedDuration::from_mins(2));
    }
    assert_eq!(waits(&app).await, []);
}

/// One of a kind that was taken out of the program lies there for nobody: it is seen, and can be dropped.
#[tokio::test]
async fn one_of_a_kind_the_program_has_no_more_is_seen() {
    let app = TestApp::start(app(), &[]).await;
    let id: i64 = app
        .sql(
            "INSERT INTO roka_tasks.task (name, input, cause, at) VALUES ('ends.gone', '{}', 'test', $1) RETURNING id",
            &[&app.now()],
        )
        .await[0];
    assert_eq!(app.work().await, 0);
    assert_eq!(waits(&app).await, [], "a newer program may take it up yet");
    app.later(SignedDuration::from_mins(6));
    let said = (
        "ends.gone".to_owned(),
        "this program has no such task".to_owned(),
    );
    assert_eq!(waits(&app).await, [said]);
    let late = app.program.unattended().await.unwrap();
    assert!(late.iter().any(|one| one.what == "ends.gone"), "{late:?}");
    resolve(&app, id, "drop", "old").await.ok();
    assert_eq!(waits(&app).await, []);
}

/// Where no instance looks after the rounds or has places for a lane, every instance says so.
#[tokio::test]
async fn what_no_instance_does_is_seen() {
    let app = with(app(), "once").await;
    app.rounds().await;
    let late = || async {
        let all = app.program.unattended().await.unwrap();
        all.into_iter().map(|one| one.what).collect::<Vec<_>>()
    };
    assert_eq!(late().await, [""; 0]);
    app.later(SignedDuration::from_mins(66));
    assert_eq!(late().await, ["io", "rounds"]);
    app.rounds().await;
    app.work().await;
    assert_eq!(late().await, [""; 0]);
}

#[derive(Deserialize, Schema)]
struct Said {
    topic: String,
    keys: Vec<String>,
}

async fn says(tx: Tx, Json(all): Json<Vec<Said>>) -> Result<()> {
    for said in &all {
        for key in &said.keys {
            tx.say(&said.topic, key, json!({"key": key}))?;
        }
    }
    Ok(())
}

/// A system that says what it is told to, and hears `heard`, but for what it finds bad.
fn says_and_hears(kept: &Kept, took: &Arc<Mutex<Vec<String>>>, bad: &Arc<AtomicU32>) -> App {
    let (took, bad) = (took.clone(), bad.clone());
    let ear = Ear::new("heard", "ends", move |_, all| {
        let (took, bad) = (took.clone(), bad.clone());
        async move {
            if bad.load(Ordering::SeqCst) == 1 && all.iter().any(|m| m.key.ends_with(b"bad")) {
                return Err(refuse("bad"));
            }
            took.lock().unwrap().extend(
                all.iter()
                    .map(|m| m.key_in_words().unwrap().replace('\0', "")),
            );
            Ok(())
        }
    });
    let routes = [post("/api/says", SIGNED_IN, says)];
    App::new("ends", "0.1.0")
        .module(Module::new("ends").routes(routes))
        .streams(kept.clone())
        .hear(ear)
}

#[tokio::test]
async fn one_that_cannot_be_said_holds_up_nothing() {
    let kept = Kept::default();
    let app = TestApp::start(says_and_hears(&kept, &Arc::default(), &Arc::default()), &[]).await;
    kept.missing("away", true);
    kept.refuses("large", true);
    let all = json!([
        {"topic": "away", "keys": ["1"]},
        {"topic": "there", "keys": ["a", "large", "b"]}
    ]);
    app.admin().await.post("/api/says", all).await.ok();
    let cx = app.context();
    let streams = cx.shared::<Streams>().unwrap();
    streams.carry(cx).await.unwrap();
    assert_eq!(kept.said("there"), ["a", "b"]);
    // What is refused waits for a person; a topic that is not there yet is waited for.
    let [(name, why)] = &waits(&app).await[..] else {
        panic!("what is refused does not wait for a person")
    };
    assert_eq!(
        (name.as_str(), why.as_str()),
        ("roka.streams.say", "large is not taken")
    );
    let left: Vec<String> = app.sql("SELECT topic FROM roka_streams.said", &[]).await;
    assert_eq!(left, ["away"]);
    kept.refuses("large", false);
    let id = stopped(&app).await[0].id;
    resolve(&app, id, "retry", "larger now").await.ok();
    app.work().await;
    assert_eq!(kept.said("there"), ["a", "b", "large"]);
    assert_eq!(waits(&app).await, []);
}

#[tokio::test]
async fn one_that_cannot_be_taken_in_waits_for_a_person_and_is_taken_in_once() {
    let (kept, took) = (Kept::default(), Arc::new(Mutex::new(Vec::new())));
    let bad = Arc::new(AtomicU32::new(1));
    let app = TestApp::start(says_and_hears(&kept, &took, &bad), &[]).await;
    let cx = app.context().clone();
    let (stop, stops) = tokio::sync::watch::channel(false);
    let streams = cx.shared::<Streams>().unwrap();
    let runs = tokio::spawn({
        let cx = cx.clone();
        async move { streams.run(&cx, &stops).await }
    });
    // The bad one comes twice, with one mark.
    for key in ["a", "bad", "b", "bad"] {
        kept.tell(
            "heard",
            Message {
                // Neither need be words, nor what the database keeps as such.
                mark: Some([key.as_bytes(), b"\xff\0"].concat()),
                key: [b"\0", key.as_bytes()].concat(),
                body: b"\xff\0".to_vec(),
            },
        );
    }
    kept.heard("heard", "ends").await;
    assert_eq!(*took.lock().unwrap(), ["a", "b"]);
    let [(name, why)] = &waits(&app).await[..] else {
        panic!("not one waits for a person: {:?}", waits(&app).await)
    };
    assert_eq!(
        (name.as_str(), why.as_str()),
        ("roka.streams.hear", "refused: 422 bad")
    );
    bad.store(0, Ordering::SeqCst);
    let id = stopped(&app).await[0].id;
    resolve(&app, id, "retry", "mended").await.ok();
    app.work().await;
    assert_eq!(*took.lock().unwrap(), ["a", "b", "bad"]);
    stop.send_replace(true);
    runs.await.unwrap();
}
