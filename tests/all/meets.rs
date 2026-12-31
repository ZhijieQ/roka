#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Arc;

use roka::prelude::*;
use roka_testing::{TestApp, json};

use crate::none_begins;

struct Shelved {
    name: String,
}
impl Happening for Shelved {
    const NAME: &'static str = "shelves.shelved";
}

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
    ann.post("/api/shelves", json!("acid"))
        .await
        .refused(422, "not_beside_food");
    let sql = "SELECT count(*) FROM through.consignment WHERE name = 'acid'";
    assert_eq!(app.sql::<i64>(sql, &[]).await, [0]);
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

struct StillThere;
impl Question for StillThere {
    const NAME: &'static str = "shelves.still_there";
    type Answer = Vec<String>;
}

fn clears() -> Module {
    async fn still_there(db: Reader) -> Result<Json<Vec<Vec<String>>>> {
        db.ask_each(StillThere).await.map(Json)
    }
    let routes = [get("/api/still-there", SIGNED_IN, still_there)];
    Module::new("clears")
        .asks_each::<StillThere>()
        .routes(routes)
}

#[tokio::test]
async fn what_each_knows_a_part_of_all_answer_in_their_order() {
    let has = |name: &'static str| {
        Module::new(name)
            .answers(move |_: Reader, _: Arc<StillThere>| async move { Ok(vec![name.to_owned()]) })
    };
    let app = system()
        .module(clears())
        .module(has("jars"))
        .module(has("boxes"));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    let seen = ann.get("/api/still-there").await.ok();
    assert_eq!(seen, json!([["jars"], ["boxes"]]));
    let alone = TestApp::start(system().module(clears()), &[]).await;
    let ann = alone.person("ann").await;
    assert_eq!(ann.get("/api/still-there").await.ok(), json!([]));
    let one = Module::new("one").asks::<StillThere>();
    none_begins([(
        system().module(clears()).module(one).module(has("jars")),
        "shelves.still_there is asked of each who knows by the module clears, and of one alone by the module one",
    )])
    .await;
}

const COUNT: Permission = Permission::new("shelves.count", "Count what is there");
const POUR: Permission = Permission::new("jars.pour", "Pour out of a jar");
const KEEPER: Role = Role::new("keeper", "Keeper", &[COUNT]);

#[tokio::test]
async fn a_role_holds_what_each_module_puts_into_it() {
    let route = |at: &'static str, may| {
        get(at, may, async |_: Reader| -> Result<Json<bool>> {
            Ok(Json(true))
        })
    };
    let shelves = || Module::new("shelves").role(KEEPER);
    let jars = || Module::new("jars").role_holds(&KEEPER, &[POUR]);
    let app = system()
        .module(jars().routes([route("/api/pour", POUR)]))
        .module(shelves().routes([route("/api/count", COUNT)]));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    app.grant(&ann.account().await, "keeper", None).await;
    for at in ["/api/pour", "/api/count"] {
        ann.get(at).await.ok();
    }
    let roles = &app.program.parts().unwrap()["roles"];
    let keeper = roles.as_array().unwrap().iter();
    let keeper = keeper.filter(|one| one["name"] == "keeper");
    assert_eq!(
        keeper.map(|one| &one["permissions"]).collect::<Vec<_>>(),
        [&json!(["shelves.count", "jars.pour"])]
    );
    none_begins([(
        system().module(jars()),
        "the module jars puts something into the role keeper, which no module brings: Module::role",
    )])
    .await;
}

const EACH_DAY: Permission = Permission::new("shelves.each_day", "Say how often it is counted");
const HOW_FULL: Permission = Permission::new("shelves.how_full", "Say how full a shelf may be");
const OFTEN: Setting<i32> = Setting::new("shelves.often", "Counts a day", || 1);
const FULL: Setting<i32> =
    Setting::new("shelves.full", "How full a shelf may be", || 9).changed_by(HOW_FULL);

#[tokio::test]
async fn a_setting_is_changed_by_whom_it_names_and_the_others_by_whom_the_module_does() {
    let shelves = Module::new("shelves")
        .settings_by(EACH_DAY)
        .setting(&OFTEN)
        .setting(&FULL)
        .role(Role::new("often", "Often", &[EACH_DAY]))
        .role(Role::new("full", "Full", &[HOW_FULL]));
    let app = TestApp::start(system().module(shelves), &[]).await;
    for (may, other) in [("often", "full"), ("full", "often")] {
        let who = app.person(may).await;
        app.grant(&who.account().await, may, None).await;
        let at = |name: &str| format!("/api/settings/shelves.{name}");
        who.put(&at(may), json!({"value": 4})).await.ok();
        who.put(&at(other), json!({"value": 4}))
            .await
            .refused(403, "not_allowed");
        let seen = who.get("/api/settings").await.ok();
        let seen = seen.as_array().unwrap().iter().map(|one| &one["name"]);
        assert_eq!(seen.collect::<Vec<_>>(), [&format!("shelves.{may}")]);
    }
}

#[tokio::test]
async fn what_does_not_meet_does_not_start() {
    let more = Module::new("more").answers(how_many);
    none_begins([
        (
            system().module(shelves()),
            "the module shelves asks shelves.how_many, and no module answers it: Module::answers, or Module::asks_maybe where it goes on without",
        ),
        (
            system().module(shelves()).module(counts()).module(more),
            "shelves.how_many is answered twice: in the module counts and in the module more",
        ),
        (
            system().module(guards()),
            "the module guards hears shelves.shelved, which no module tells: Module::tells",
        ),
    ])
    .await;
}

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

struct Held {
    nth: u128,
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
