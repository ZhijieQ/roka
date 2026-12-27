//! What people are told (notices), and other systems (webhooks), where they are many.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use roka::{notices::Channel, prelude::*};
use roka_testing::{Receiver, TestApp, Value, json};

use crate::none_begins;

async fn tell(tx: Tx, Json(whom): Json<Vec<Id<Account>>>) -> Result<()> {
    tx.notify_all(&whom, Notice::new("fair.opens", "The fair opens"))
}

fn fair() -> App {
    App::new("told", "0.1.0").module(Module::new("fair").notices(&["fair.opens"]).routes([post(
        "/api/fair",
        SIGNED_IN,
        tell,
    )]))
}

/// A way out that only keeps what went by it.
#[derive(Default)]
struct Paper(Mutex<Vec<String>>);
impl Channel for Paper {
    fn name(&self) -> &'static str {
        "paper"
    }
    fn reaches<'a>(&'a self, _: &'a Reader, _: Id<Account>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async { Ok(true) })
    }
    fn send(&self, _: &Tx, _: Id<Account>, text: &str, _: Option<&str>) -> Result<()> {
        self.0.lock().unwrap().push(text.to_owned());
        Ok(())
    }
}
impl Paper {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

#[derive(Deserialize, Schema)]
struct Arrived {
    whom: Vec<Id<Account>>,
    crates: usize,
}

/// Tells these people of crates that came, of each by itself.
async fn arrived(tx: Tx, Json(input): Json<Arrived>) -> Result<()> {
    for n in 0..input.crates {
        let id = tx.new_id();
        let name = format!("crate {n}");
        let said = Notice::new("crate.came", format!("{name} came")).about(id);
        tx.insert(&Consignment { id, name }).await?;
        tx.notify_all(&input.whom, said)?;
    }
    Ok(())
}

/// Tells of a thing of a kind that no module has.
async fn told_of_nothing(tx: Tx) -> Result<()> {
    let id: Id<Unheard> = tx.new_id();
    tx.notify(
        tx.account()?,
        Notice::new("crate.came", "It came").about(id),
    )
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Unheard {
    id: Id<Unheard>,
}
impl Resource for Unheard {
    const NAME: &'static str = "unheard";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

/// A yard whose people are told on paper of every crate that comes.
fn yard(paper: &Arc<Paper>) -> App {
    App::new("told", "0.1.0")
        .migrations(migrations!("through"))
        .channel(paper.clone())
        .notices_by_default("crate.came", &["paper"])
        .module(
            Module::new("yard")
                .resource::<Consignment>()
                .notices(&["crate.came"])
                .routes([
                    post("/api/arrived", SIGNED_IN, arrived),
                    post("/api/told-of-nothing", SIGNED_IN, told_of_nothing),
                ]),
        )
}

#[tokio::test]
async fn many_are_told_of_a_record_outside_in_as_many_trips_as_one() {
    let paper = Arc::new(Paper::default());
    let app = TestApp::start(yard(&paper), &[]).await;
    let ann = app.person("ann").await;
    let mut costs = Vec::new();
    for many in [1, 60] {
        let whom = people(&app, many).await;
        ann.post("/api/arrived", json!({"whom": whom, "crates": 1}))
            .await
            .ok();
        let before = app.trips();
        app.work().await;
        costs.push(app.trips() - before);
        assert_eq!(paper.take().len(), many as usize);
    }
    assert_eq!(costs[0], costs[1], "{costs:?}");
}

/// What comes within ten minutes goes together, and of very many only the first are told one by one.
#[tokio::test]
async fn very_many_go_together_and_say_how_many_more_there_are() {
    let paper = Arc::new(Paper::default());
    let app = TestApp::start(yard(&paper), &[]).await;
    let ann = app.person("ann").await;
    let me = ann.account().await;
    for crates in [1, 30] {
        let came = json!({"whom": [me], "crates": crates});
        ann.post("/api/arrived", came).await.ok();
        app.work().await;
    }
    assert_eq!(paper.take().len(), 1);
    app.later(SignedDuration::from_mins(10));
    app.work().await;
    let all = paper.take();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].matches("\n- ").count(), 20, "{all:?}");
    assert!(all[0].starts_with("30 of the same kind"), "{all:?}");
    assert!(all[0].ends_with("and 10 more, in your inbox"), "{all:?}");
}

/// Two that tell the same person at once do not both find that nothing went lately.
#[tokio::test]
async fn two_at_once_tell_him_once() {
    let paper = Arc::new(Paper::default());
    let app = TestApp::start(yard(&paper), &[]).await;
    let ann = app.person("ann").await;
    let me = ann.account().await;
    // Until both have looked, nobody comes to say what went.
    let db = app.owner_connection().await;
    let held = "BEGIN; LOCK TABLE roka_notices.sent IN EXCLUSIVE MODE";
    db.batch_execute(held).await.unwrap();
    for _ in 0..2 {
        ann.post("/api/arrived", json!({"whom": [me], "crates": 1}))
            .await
            .ok();
    }
    let let_go = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        db.batch_execute("COMMIT").await.unwrap();
    };
    tokio::join!(app.work(), app.work(), let_go);
    assert_eq!(paper.take().len(), 1);
}

#[tokio::test]
async fn what_is_no_kind_of_the_system_is_said_at_once() {
    let paper = Arc::new(Paper::default());
    let app = TestApp::start(yard(&paper), &[]).await;
    let ann = app.person("ann").await;
    let said = ann.post("/api/told-of-nothing", json!({})).await;
    assert_eq!(said.status, 500);
    let chosen = json!({"chosen": [{"kind": "crate.cane", "channel": "paper"}]});
    ann.put("/api/me/notices/choices", chosen)
        .await
        .refused(422, "kind_unknown");
}

#[tokio::test]
async fn two_ways_out_of_one_name_do_not_start() {
    let paper = Arc::new(Paper::default());
    none_begins([(
        yard(&paper).channel(Arc::new(Paper::default())),
        "two ways out of notices are called paper",
    )])
    .await;
}

/// So many who are there and never came in.
async fn people(app: &TestApp, many: i32) -> Vec<uuid::Uuid> {
    app.sql(
        "INSERT INTO roka_accounts.account (id, kind, state, created_at) SELECT gen_random_uuid(), 'person', 'active', now() FROM generate_series(1, $1) RETURNING id",
        &[&many],
    )
    .await
}

#[tokio::test]
async fn many_are_told_the_same_in_as_many_trips_as_one_and_each_once() {
    let app = TestApp::start(fair(), &[]).await;
    let ann = app.person("ann").await;
    let mut costs = Vec::new();
    for many in [1, 50] {
        let whom = people(&app, many).await;
        let before = app.trips();
        ann.post("/api/fair", json!(whom)).await.ok();
        app.work().await;
        costs.push(app.trips() - before);
        let told: Vec<i64> = app
            .sql(
                "SELECT count(*) FROM roka_notices.notice WHERE shown AND account_id = ANY ($1)",
                &[&whom],
            )
            .await;
        assert_eq!(told, [i64::from(many)]);
    }
    assert_eq!(costs[0], costs[1], "{costs:?}");
    // Named twice, told once.
    let me = ann.account().await;
    ann.post("/api/fair", json!([me, me])).await.ok();
    app.work().await;
    assert_eq!(ann.get("/api/me/notices").await.ok()["unread"], 1);
    let choices = ann.get("/api/me/notices/choices").await.ok();
    assert!(
        choices["kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("fair.opens"))
    );
}

#[tokio::test]
async fn of_very_many_unread_a_hundred_are_counted() {
    let app = TestApp::start(fair(), &[]).await;
    let ann = app.person("ann").await;
    let me = ann.account().await;
    app.sql::<i32>(
        r#"INSERT INTO roka_notices.notice (id, account_id, kind, said, shown, at) SELECT gen_random_uuid(), $1::text::uuid, 'fair.opens', '{"plain":"x"}', true, now() FROM generate_series(1, 300) RETURNING 1"#,
        &[&me],
    )
    .await;
    assert_eq!(ann.get("/api/me/notices").await.ok()["unread"], 100);
    ann.post("/api/me/notices/read", json!({})).await.ok();
    assert_eq!(ann.get("/api/me/notices").await.ok()["unread"], 0);
}

/// A thing other systems are told of.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}
impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

async fn put_in(tx: Tx, Json(many): Json<usize>) -> Result<()> {
    for _ in 0..many {
        let id = tx.new_id();
        let name = "crate".to_owned();
        tx.insert(&Consignment { id, name }).await?;
    }
    Ok(())
}

fn parcels() -> App {
    App::new("told", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Consignment>()
                .routes([post("/api/parcels", SIGNED_IN, put_in)]),
        )
}

#[tokio::test]
async fn one_that_is_down_holds_up_no_other_and_uses_up_no_tries_of_what_waits() {
    let (good, dead) = (Receiver::start().await, Receiver::start().await);
    dead.answers(500);
    let allow = format!("{},{}", good.allow(), dead.allow());
    let app = TestApp::start(parcels(), &[("APP_OUTGOING_ALLOW", &allow)]).await;
    let admin = app.admin().await;
    let ann = app.person("ann").await;
    let me = ann.account().await;
    for to in [&dead, &good] {
        let hook = json!({"url": to.url, "kinds": ["consignment"], "account_id": me});
        admin.post("/api/hooks", hook).await.ok();
    }
    ann.post("/api/parcels", json!(500)).await.ok();
    // What is to be told is written down in few trips, however much it is.
    let mut costs = 0;
    for _ in 0..100 {
        let before = app.trips();
        app.program.run_round("hooks.tail").await.unwrap();
        costs = app.trips() - before;
        let written: Vec<i64> = app
            .sql("SELECT count(*) FROM roka_hooks.delivery", &[])
            .await;
        if written == [1000] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // It looks twice, as the first look was a full one.
    assert!(costs < 20, "{costs} trips for a round of 500 changes");
    let (began, before) = (Instant::now(), app.trips());
    app.work().await;
    let (took, trips) = (began.elapsed(), app.trips() - before);
    assert_eq!(good.take().len(), 500);
    assert!(
        trips < 500,
        "{trips} trips to send 500, some written down together, in {took:?}"
    );
    // A few of the first, and then one at a time.
    assert_eq!(dead.take().len(), 20);
    let untried = "SELECT count(*) FROM roka_hooks.delivery WHERE state = 'waiting' AND tries = 0";
    assert_eq!(app.sql::<i64>(untried, &[]).await, [480]);
    app.later(SignedDuration::from_secs(70));
    app.work().await;
    assert_eq!(dead.take().len(), 1);
    // Up again: one goes through, and then all of them.
    dead.answers(200);
    for _ in 0..3 {
        app.later(SignedDuration::from_mins(20));
        app.work().await;
    }
    assert_eq!(dead.take().len(), 500);
    let hooks = admin.get("/api/hooks").await.ok();
    assert!(
        hooks
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["failing_since"] == Value::Null && h["active"] == true)
    );
}
