//! What is done where the address does not say it: to a record of another kind, or in making one; and who may not is told apart from
//! what cannot be done now.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

const HALL: Place = Place::new("hall");
const MAKE: Permission = Permission::new("wishes.make", "Make a wish").in_places(&[HALL]);
const GUEST: Role = Role::new("guest", "Makes wishes in a hall", &[MAKE]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Wish {
    id: Id<Wish>,
    hall_id: Id<Hall>,
    made_by: Id<Account>,
    passed: bool,
}
impl Resource for Wish {
    const NAME: &'static str = "wish";
    const TABLE: &'static str = "through.wish";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HALL.in_column(Wish::hall_id)]
    }
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![passing()]
    }
}

/// His own only, which is no matter of when; and once.
fn passing() -> Operation<Wish> {
    Operation::new("pass", anyone())
        .when(Wish::made_by.is_caller(), Code::forbidden("not_your_wish"))
        .tells("made_by", Wish::made_by)
        .needs(Wish::passed.is(false), "passed_already")
}
/// Makes one, in a hall where he may; none that is passed from the first.
fn wishing() -> Operation<Wish> {
    Operation::new("wish", may(MAKE)).needs(Wish::passed.is(false), "passed_already")
}

/// Only its place matters here.
struct Hall;

#[derive(Deserialize, Schema)]
struct Which {
    wish: Id<Wish>,
}
async fn pass(tx: Tx, Path(_): Path<Id<Hall>>, Json(which): Json<Which>) -> Result<()> {
    let mut one = tx.lock(which.wish, passing()).await?;
    one.passed = true;
    tx.save(&mut one).await
}

#[derive(Deserialize, Schema)]
struct Wanted {
    passed: bool,
}
async fn wish(
    tx: Tx,
    Path(hall_id): Path<Id<Hall>>,
    Json(wanted): Json<Wanted>,
) -> Result<Json<Id<Wish>>> {
    let one = Wish {
        id: tx.new_id(),
        hall_id,
        made_by: tx.account()?,
        passed: wanted.passed,
    };
    tx.insert_by(&one, wishing()).await?;
    Ok(Json(one.id))
}

fn wishes() -> App {
    let module = Module::new("wishes")
        .resource::<Wish>()
        .nested_place(HALL, "SELECT id, within_id FROM through.hall")
        .role(GUEST)
        .routes([
            get(
                "/api/wishes/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Wish>>| db.open(id).await.map(Json),
            ),
            post("/api/halls/{hall}/wishes", SIGNED_IN, wish).does(wishing()),
            post("/api/halls/{hall}/wishes/pass", SIGNED_IN, pass).does(passing()),
        ]);
    App::new("wishes", "0.1.0")
        .migrations(migrations!("through"))
        .module(module)
}

#[tokio::test]
async fn one_is_made_by_whom_the_operation_lets_and_who_may_not_is_told_apart() {
    let app = TestApp::start(wishes(), &[]).await;
    let halls = "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'one'), (gen_random_uuid(), NULL, 'other') RETURNING id::text";
    let halls = app.sql::<String>(halls, &[]).await;
    let (hall, other) = (halls[0].as_str(), halls[1].as_str());
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    app.grant(&ann.account().await, "guest", Some(("hall", hall)))
        .await;
    let at = |hall: &str| format!("/api/halls/{hall}/wishes");

    // Not where he holds nothing, nor as it may not be; and then there is none.
    let refused = ann.post(&at(other), json!({"passed": false})).await;
    refused.refused(403, "not_allowed");
    let refused = bob.post(&at(hall), json!({"passed": false})).await;
    refused.refused(403, "not_allowed");
    let refused = ann.post(&at(hall), json!({"passed": true})).await;
    refused.refused(422, "passed_already");
    let count = "SELECT count(*) FROM through.wish";
    assert_eq!(app.sql::<i64>(count, &[]).await, [0]);

    // Made, it is in the audit once, as made, by the grant that let her.
    let id = ann.post(&at(hall), json!({"passed": false})).await.ok();
    let id = id.as_str().unwrap();
    let said = "SELECT op || ' ' || (SELECT count(*) FROM unnest(grants))::text FROM roka.audit WHERE record_id::text = $1";
    assert_eq!(app.sql::<String>(said, &[&id]).await, ["insert 1"]);

    // It is not Bob's, whatever is done to it: 403 with the code, and the page of the record says nothing of it.
    let passes = format!("{}/pass", at(hall));
    let refused = bob.post(&passes, json!({"wish": id})).await;
    refused.refused(403, "not_your_wish");
    let told = json!({"made_by": ann.account().await});
    assert_eq!(refused.body["values"], told);
    let seen = bob.get(&format!("/api/wishes/{id}")).await.ok();
    assert_eq!(seen["can"], json!([]));

    ann.post(&passes, json!({"wish": id})).await.ok();
    let again = ann.post(&passes, json!({"wish": id})).await;
    again.refused(422, "passed_already");
}

/// The same code cannot be both: whoever reads it would not know which.
#[tokio::test]
#[should_panic(expected = "Code::forbidden in both or in neither")]
async fn a_code_is_that_he_may_not_or_that_it_cannot_be_done_now() {
    let module = Module::new("halls").resource::<Wish>().routes([post(
        "/api/halls/{hall}/wishes/pass",
        SIGNED_IN,
        pass,
    )
    .does(passing())
    .refuses(&["not_your_wish"])]);
    let app = App::new("wishes", "0.1.0").migrations(migrations!("through"));
    let module = module.nested_place(HALL, "SELECT id, within_id FROM through.hall");
    TestApp::start(app.module(module), &[]).await;
}
