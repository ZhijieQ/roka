//! What people are told (notices), and other systems (webhooks), where they are many.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::{Duration, Instant};

use roka::prelude::*;
use roka_testing::{Receiver, TestApp, Value, json};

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
