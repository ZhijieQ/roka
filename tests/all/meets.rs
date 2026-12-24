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
    expected = "the module shelves asks shelves.how_many, and no module answers it: Module::answers"
)]
async fn what_nobody_answers_does_not_start() {
    TestApp::start(system().module(shelves()), &[]).await;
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
