//! Two steps of one record that one person does not both do ([`Resource::apart`]): whoever made a loan does not approve it, and whoever
//! approved it does not pay it out.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::{permissions::who_may, prelude::*};
use roka_testing::{Answer, Client, TestApp};

use crate::none_begins_with_a_database;
use uuid::Uuid;

use crate::stand_in::{NORTH, OFFICE, stands_in};

const LOOK: Permission = Permission::new("loans.look", "See loans").in_places(&[OFFICE]);
const WORK: Permission =
    Permission::new("loans.work", "Make, approve and pay").in_places(&[OFFICE]);
const BANKER: Role = Role::new("banker", "Banker", &[LOOK, WORK]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Asked,
    Approved,
    Paid,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Loan {
    id: Id<Loan>,
    owner_id: Option<Id<Account>>,
    office_id: Uuid,
    state: State,
    amount: i64,
    note: String,
    pay_by: Option<Timestamp>,
}
impl Resource for Loan {
    const NAME: &'static str = "loan";
    const TABLE: &'static str = "through.loan";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![OFFICE.in_column(Loan::office_id)]
    }
    fn visible() -> Rule<Self> {
        may(LOOK)
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![approving(), paying(), changing()]
    }
    fn apart() -> &'static [(&'static str, &'static str)] {
        &[(MADE, "approve"), ("pay", "approve")]
    }
}

fn approving() -> Operation<Loan> {
    Operation::new("approve", may(WORK)).when(Loan::state.is(State::Asked), "loan_not_asked")
}
fn paying() -> Operation<Loan> {
    Operation::new("pay", may(WORK)).when(Loan::state.is(State::Approved), "loan_not_approved")
}
fn changing() -> Operation<Loan> {
    Operation::new("change", may(WORK))
}

fn new(tx: &Tx) -> Loan {
    Loan {
        id: tx.new_id(),
        owner_id: None,
        office_id: NORTH.parse().unwrap(),
        state: State::Asked,
        amount: 1,
        note: String::new(),
        pay_by: None,
    }
}

async fn make(tx: Tx) -> Result<Created<Loan>> {
    tx.require(WORK, OFFICE.at(NORTH.parse::<Uuid>().unwrap()))?;
    let it = new(&tx);
    tx.insert(&it).await?;
    Ok(Created(it))
}
async fn approve(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<Json<Opened<Loan>>> {
    let mut it = tx.lock(id, approving()).await?;
    it.state = State::Approved;
    tx.save(&mut it).await?;
    tx.open(id).await.map(Json)
}
async fn pay(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let mut it = tx.lock(id, paying()).await?;
    it.state = State::Paid;
    tx.save(&mut it).await
}
/// Looks whether it could be approved, and does nothing.
async fn weigh(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let it = tx.lock(id, approving()).await?;
    tx.unchanged(&it)
}
/// Pays it out in another place, and leaves the loan as it is.
async fn elsewhere(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<Json<Opened<Loan>>> {
    let it = tx.lock(id, paying()).await?;
    let mut other = new(&tx);
    other.note = "paid out".to_owned();
    tx.insert(&other).await?;
    tx.unchanged(&it)?;
    tx.open(id).await.map(Json)
}
/// Opened anew: it may be approved again.
async fn change(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let mut it = tx.lock(id, changing()).await?;
    it.state = State::Asked;
    tx.save(&mut it).await
}
/// Approves it and pays it out in one go.
async fn both(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let mut it = tx.lock(id, approving()).await?;
    it.state = State::Approved;
    tx.save(&mut it).await?;
    let mut it = tx.lock(id, paying()).await?;
    it.state = State::Paid;
    tx.save(&mut it).await
}
async fn who(db: Reader, Path(id): Path<Id<Loan>>) -> Result<Json<Vec<Id<Account>>>> {
    db.find(id).await?;
    who_may(&db, id, approving()).await.map(Json)
}
async fn remove(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let it = tx.lock(id, may(WORK)).await?;
    tx.delete(&it).await
}

fn app() -> App {
    let loans = Module::new("loans")
        .place(OFFICE)
        .resource::<Loan>()
        .role(BANKER)
        .routes([
            list(
                "/api/loans",
                SIGNED_IN,
                Listing::<Loan>::new().can(["approve", "pay"]),
            ),
            get(
                "/api/loans/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Loan>>| db.open(id).await.map(Json),
            ),
            get("/api/loans/{id}/who", SIGNED_IN, who),
            post("/api/loans", WORK, make),
            post("/api/loans/{id}/approve", SIGNED_IN, approve),
            post("/api/loans/{id}/pay", SIGNED_IN, pay),
            post("/api/loans/{id}/weigh", SIGNED_IN, weigh).refuses(&["loan_not_asked"]),
            post("/api/loans/{id}/both", SIGNED_IN, both)
                .refuses(&["loan_not_asked", "loan_not_approved"])
                .refuses(&[Code::forbidden(SAME)]),
            post("/api/loans/{id}/elsewhere", SIGNED_IN, elsewhere).does(paying()),
            put("/api/loans/{id}", SIGNED_IN, change),
            delete("/api/loans/{id}", SIGNED_IN, remove),
        ]);
    App::new("loans", "0.1.0")
        .migrations(migrations!("through"))
        .module(loans)
}

async fn banker(app: &TestApp, name: &str) -> Client {
    let who = app.person(name).await;
    app.grant(&who.account().await, "banker", Some(("office", NORTH)))
        .await;
    who
}
async fn made(who: &Client) -> String {
    let made = who.post("/api/loans", json!({})).await.ok();
    made["id"].as_str().unwrap().to_owned()
}
async fn does(who: &Client, what: &str, id: &str) -> Answer {
    who.post(&format!("/api/loans/{id}/{what}"), json!({}))
        .await
}
/// How it stands with something that can be done with it: `null` where it is not there to be done.
async fn can(who: &Client, what: &str, id: &str) -> Value {
    let opened = who.get(&format!("/api/loans/{id}")).await.ok();
    let all = opened["can"].as_array().unwrap().iter();
    let mut its = all.filter(|one| one["name"] == what);
    its.next().cloned().unwrap_or_default()
}
async fn listed(who: &Client, what: &str) -> usize {
    let all = who.get(&format!("/api/loans?can={what}")).await.ok();
    all["data"].as_array().unwrap().len()
}

const SAME: &str = "done_by_the_same";

#[tokio::test]
async fn who_did_the_one_does_not_do_the_other_and_every_page_says_so() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        banker(&app, "ann").await,
        banker(&app, "ben").await,
        banker(&app, "cid").await,
    );
    let one = made(&ann).await;
    // Done, looked at, listed and asked who may: one answer.
    does(&ann, "approve", &one).await.refused(403, SAME);
    assert_eq!(
        can(&ann, "approve", &one).await,
        json!({"name": "approve", "code": SAME})
    );
    assert_eq!(listed(&ann, "approve").await, 0);
    assert_eq!(can(&ben, "approve", &one).await, json!({"name": "approve"}));
    assert_eq!(listed(&ben, "approve").await, 1);
    let may = ben.get(&format!("/api/loans/{one}/who")).await.ok();
    let may = may.as_array().unwrap();
    assert!(!may.contains(&json!(ann.account().await)), "{may:?}");
    assert!(may.contains(&json!(ben.account().await)), "{may:?}");
    // What was only looked at, and what came to nothing, was not done.
    does(&ben, "weigh", &one).await.ok();
    does(&ben, "pay", &one)
        .await
        .refused(422, "loan_not_approved");
    // The answer to what he did says already what he does no more.
    let done = does(&ben, "approve", &one).await.ok();
    let no = json!({"name": "pay", "code": SAME});
    assert!(done["can"].as_array().unwrap().contains(&no), "{done}");
    does(&ben, "pay", &one).await.refused(403, SAME);
    assert_eq!(listed(&ben, "pay").await, 0);
    // She made it, and that is not kept apart from paying it.
    does(&ann, "pay", &one).await.ok();
    // Whichever of the two came first: she paid it, so she does not approve it when it is opened anew. It stays so.
    cid.put(&format!("/api/loans/{one}"), json!({})).await.ok();
    does(&ann, "approve", &one).await.refused(403, SAME);
    does(&cid, "approve", &one).await.ok();
    does(&cid, "pay", &one).await.refused(403, SAME);
}

#[tokio::test]
async fn both_in_one_transaction_is_refused_too_and_nothing_of_it_is_done() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben) = (banker(&app, "ann").await, banker(&app, "ben").await);
    let one = made(&ann).await;
    does(&ben, "both", &one).await.refused(403, SAME);
    assert_eq!(can(&ben, "approve", &one).await, json!({"name": "approve"}));
}

#[tokio::test]
async fn a_step_that_leaves_the_record_as_it_is_is_done_where_anything_was_changed() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        banker(&app, "ann").await,
        banker(&app, "ben").await,
        banker(&app, "cid").await,
    );
    let one = made(&ann).await;
    does(&ben, "approve", &one).await.ok();
    does(&cid, "elsewhere", &one).await.ok();
    cid.put(&format!("/api/loans/{one}"), json!({})).await.ok();
    does(&cid, "approve", &one).await.refused(403, SAME);
}

#[tokio::test]
async fn who_stands_in_for_another_counts_as_both() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        banker(&app, "ann").await,
        app.person("ben").await,
        banker(&app, "cid").await,
    );
    let until = json!({"until": app.now() + SignedDuration::from_hours(24)});
    stands_in(&ann, &ben, &["banker"], until).await;
    // What she made he does not approve in her place.
    let hers = made(&ann).await;
    does(&ben, "approve", &hers).await.refused(403, SAME);
    assert_eq!(listed(&ben, "approve").await, 0);
    // What he made in her place neither of them approves.
    let his = made(&ben).await;
    does(&ben, "approve", &his).await.refused(403, SAME);
    does(&ann, "approve", &his).await.refused(403, SAME);
    // By a right of his own he does what is his own: she made the one, and he the other.
    app.grant(&ben.account().await, "banker", Some(("office", NORTH)))
        .await;
    does(&ben, "approve", &his).await.refused(403, SAME);
    does(&ben, "approve", &hers).await.ok();
    does(&cid, "approve", &his).await.ok();
}

#[tokio::test]
async fn it_does_not_go_with_the_audit_but_with_the_record_and_the_system_did_nothing() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben) = (banker(&app, "ann").await, banker(&app, "ben").await);
    let one = made(&ann).await;
    let sql = "BEGIN; SELECT set_config('roka.removing', 'yes', true); DELETE FROM roka.audit WHERE kind = 'loan'; COMMIT";
    app.owner_connection()
        .await
        .batch_execute(sql)
        .await
        .unwrap();
    does(&ann, "approve", &one).await.refused(403, SAME);
    ben.delete(&format!("/api/loans/{one}")).await.ok();
    let left = "SELECT count(*) FROM roka.step";
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
    // Made by the system, and approved by it: nobody did either.
    let by = Caller::system("a test");
    let made = app
        .context()
        .transaction(&by, &Action::new("test.make"), |tx| async move {
            let it = new(&tx);
            tx.insert(&it).await?;
            let mut it = tx.lock(it.id, approving()).await?;
            it.state = State::Approved;
            tx.save(&mut it).await?;
            Ok(it.id)
        })
        .await
        .unwrap();
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
    does(&ann, "pay", &made.to_string()).await.ok();
}

#[tokio::test]
async fn a_list_asks_it_of_all_at_once() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben) = (banker(&app, "ann").await, banker(&app, "ben").await);
    made(&ann).await;
    let before = app.trips();
    listed(&ben, "approve").await;
    let one = app.trips() - before;
    for _ in 0..20 {
        made(&ann).await;
    }
    let before = app.trips();
    assert_eq!(listed(&ben, "approve").await, 21);
    assert_eq!(app.trips() - before, one);
}

#[tokio::test]
async fn a_step_there_is_not_does_not_start() {
    #[derive(Clone, Debug, Serialize, Schema, Record)]
    struct Odd {
        id: Id<Odd>,
    }
    impl Resource for Odd {
        const NAME: &'static str = "odd";
        const TABLE: &'static str = "through.loan";
        fn visible() -> Rule<Self> {
            anyone()
        }
        fn apart() -> &'static [(&'static str, &'static str)] {
            &[(MADE, "aprove")]
        }
    }
    let it = App::new("odd", "0.1.0")
        .migrations(migrations!("through"))
        .module(Module::new("odd").resource::<Odd>());
    none_begins_with_a_database([(
        it,
        "odd keeps apart aprove, which is not among what can be done with it",
    )])
    .await;
}
