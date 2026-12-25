//! Modules that do not know each other: one tells what happened, the others do their part or refuse, in one transaction; one asks
//! what another knows; and a system in which they do not meet does not start.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Arc;

use roka::prelude::*;
use roka_testing::{TestApp, json};

/// Something was put on a shelf.
struct Shelved {
    name: String,
}
impl Happening for Shelved {
    const NAME: &'static str = "shelves.shelved";
}

/// How many there are of it by now.
struct HowMany {
    name: String,
}
impl Question for HowMany {
    const NAME: &'static str = "shelves.how_many";
    type Answer = i64;
}

async fn shelve(tx: Tx, Json(name): Json<String>) -> Result<Json<i64>> {
    tx.tell(Shelved { name: name.clone() }).await?;
    tx.ask(HowMany { name }).await.map(Json)
}

/// The one below: it knows neither of the others.
fn shelves() -> Module {
    Module::new("shelves")
        .tells::<Shelved>()
        .asks::<HowMany>()
        .routes([post("/api/shelves", SIGNED_IN, shelve)])
}

fn counts() -> Module {
    Module::new("counts")
        .hears(|tx: Tx, it: Arc<Shelved>| async move {
            tx.execute(
                "INSERT INTO through.consignment (id, name) VALUES (gen_random_uuid(), $1)",
                &[&it.name],
            )
            .await?;
            Ok(())
        })
        .answers(how_many)
}

async fn how_many(db: Reader, asked: Arc<HowMany>) -> Result<i64> {
    let sql = "SELECT count(*) FROM through.consignment WHERE name = $1";
    db.scalar(sql, &[&asked.name]).await
}

fn guards() -> Module {
    Module::new("guards")
        .hears(|_: Tx, it: Arc<Shelved>| async move { check(it.name != "acid", "not_beside_food") })
        .refuses(&["not_beside_food"])
}

fn system() -> App {
    App::new("meets", "0.1.0").migrations(migrations!("through"))
}

#[tokio::test]
async fn what_happens_is_heard_in_its_transaction_and_what_one_refuses_never_was() {
    let app = TestApp::start(
        system().module(shelves()).module(counts()).module(guards()),
        &[],
    )
    .await;
    let ann = app.person("ann").await;
    for many in [1, 2] {
        let there = ann.post("/api/shelves", json!("tea")).await.ok();
        assert_eq!(there, many, "what was heard is there to be asked");
    }
    // Refused by the second, after the first had written it down.
    ann.post("/api/shelves", json!("acid"))
        .await
        .refused(422, "not_beside_food");
    let sql = "SELECT count(*) FROM through.consignment WHERE name = 'acid'";
    assert_eq!(app.sql::<i64>(sql, &[]).await, [0]);
    // Who hears and who answers can be read off the program.
    let meets = &app.program.parts().unwrap()["meets"];
    let one = |all: &str, name: &str| {
        let all = meets[all].as_array().unwrap();
        all.iter().find(|m| m["name"] == name).cloned().unwrap()
    };
    assert_eq!(
        one("told", "shelves.shelved"),
        json!({"name": "shelves.shelved", "by": ["shelves"], "heard_by": ["counts", "guards"]})
    );
    assert_eq!(
        one("asked", "shelves.how_many"),
        json!({"name": "shelves.how_many", "by": ["shelves"], "answered_by": ["counts"]})
    );
}

#[tokio::test]
#[should_panic(
    expected = "the module shelves asks shelves.how_many, and no module answers it: Module::answers, or Module::asks_maybe where it goes on without"
)]
async fn what_nobody_answers_does_not_start() {
    TestApp::start(system().module(shelves()), &[]).await;
}

/// What is told beside the rest where the module that knows it is one of the system, and left out where it is not.
#[tokio::test]
async fn what_nobody_answers_is_none_where_it_goes_on_without() {
    async fn how_many_maybe(db: Reader) -> Result<Json<Option<i64>>> {
        let name = "tea".to_owned();
        db.ask_maybe(HowMany { name }).await.map(Json)
    }
    let looks = || {
        Module::new("looks").asks_maybe::<HowMany>().routes([get(
            "/api/looks",
            SIGNED_IN,
            how_many_maybe,
        )])
    };
    let alone = TestApp::start(system().module(looks()), &[]).await;
    let seen = alone.person("ann").await.get("/api/looks").await.ok();
    assert_eq!(seen, json!(null));
    let knows = Module::new("knows").answers(how_many);
    let both = system().module(looks()).module(knows);
    let both = TestApp::start(both, &[]).await;
    let seen = both.person("ann").await.get("/api/looks").await.ok();
    assert_eq!(seen, 0);
}

#[tokio::test]
#[should_panic(
    expected = "shelves.how_many is answered twice: in the module counts and in the module more"
)]
async fn what_two_answer_does_not_start() {
    let more = Module::new("more").answers(how_many);
    let app = system().module(shelves()).module(counts()).module(more);
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(
    expected = "the module guards hears shelves.shelved, which no module tells: Module::tells"
)]
async fn what_nobody_tells_and_somebody_hears_does_not_start() {
    TestApp::start(system().module(guards()), &[]).await;
}

/// It would go round for ever: hearing it, somebody tells it again.
#[tokio::test]
async fn what_is_told_within_itself_is_a_mistake_and_not_an_endless_round() {
    let again = Module::new("again").hears(|tx: Tx, it: Arc<Shelved>| async move {
        let name = it.name.clone();
        tx.tell(Shelved { name }).await
    });
    let app = system().module(shelves()).module(counts()).module(again);
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    let answer = ann.post("/api/shelves", json!("tea")).await;
    assert_eq!(answer.status, 500);
}

/// One that is held back holds back whoever waits for it.
struct Held {
    nth: u128,
    /// Who waits for whom: each for the one before it, or the first again for the last.
    of: u128,
    round: bool,
}
impl Happening for Held {
    const NAME: &'static str = "waits.held";
    fn about(&self) -> Option<uuid::Uuid> {
        Some(uuid::Uuid::from_u128(self.nth))
    }
}

#[derive(Deserialize, Schema)]
struct Hold {
    of: i32,
    round: bool,
}

async fn hold(tx: Tx, Json(Hold { of, round }): Json<Hold>) -> Result<()> {
    let of = u128::try_from(of)?;
    tx.tell(Held { nth: 1, of, round }).await
}

#[tokio::test]
async fn what_is_told_of_one_record_may_be_told_of_the_next_within_it() {
    let waits = Module::new("waits")
        .tells::<Held>()
        .routes([post("/api/holds", SIGNED_IN, hold)]);
    let next = Module::new("next").hears(|tx: Tx, it: Arc<Held>| async move {
        let sql = "INSERT INTO through.consignment (id, name) VALUES (gen_random_uuid(), 'held')";
        tx.execute(sql, &[]).await?;
        let (nth, of, round) = (it.nth + 1, it.of, it.round);
        if nth <= of {
            tx.tell(Held { nth, of, round }).await?;
        } else if round {
            tx.tell(Held { nth: 1, of, round }).await?;
        }
        Ok(())
    });
    let app = TestApp::start(system().module(waits).module(next), &[]).await;
    let ann = app.person("ann").await;
    let held = async || {
        let sql = "SELECT count(*) FROM through.consignment WHERE name = 'held'";
        app.sql::<i64>(sql, &[]).await
    };
    ann.post("/api/holds", json!({"of": 3, "round": false}))
        .await
        .ok();
    assert_eq!(held().await, [3]);
    // Round again to the first, it would never end; nor is a transaction for however many there are.
    for (without_an_end, why) in [
        (json!({"of": 3, "round": true}), "is told within itself"),
        (json!({"of": 40, "round": false}), "more than 16 deep"),
    ] {
        let answer = ann.post("/api/holds", without_an_end).await;
        assert_eq!(answer.status, 500);
        assert!(answer.body.to_string().contains(why), "{}", answer.body);
    }
    assert_eq!(held().await, [3]);
}
