//! An operation at its own address ([`operation`]), and what is told of it: who did which step and when, what can be done with each of a
//! list, and which files are put to a record by which.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, TestApp};
use uuid::Uuid;

use crate::stand_in::{NORTH, OFFICE, day, stands_in};

const LOOK: Permission = Permission::new("loans.look", "See loans").in_places(&[OFFICE]);
const WORK: Permission = Permission::new("loans.work", "Make and approve").in_places(&[OFFICE]);
const BANKER: Role = Role::new("banker", "Banker", &[LOOK, WORK]);
const PAPERS: &[&str] = &["application/pdf"];

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Loan {
    id: Id<Loan>,
    office_id: Uuid,
    state: String,
    amount: i64,
    note: String,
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
        vec![
            changing(),
            approving(),
            sending_back(),
            adding_papers(),
            closing(),
        ]
    }
    fn apart() -> &'static [(&'static str, &'static str)] {
        &[("change", "approve")]
    }
    fn history() -> Option<Rule<Self>> {
        Some(may(LOOK))
    }
}

fn changing() -> Operation<Loan> {
    Operation::new("change", may(WORK))
}
fn approving() -> Operation<Loan> {
    Operation::new("approve", may(WORK))
        .when(Loan::state.is("asked".to_owned()), "loan_not_asked")
        .needs(Loan::amount.more_than(0), "loan_of_nothing")
        .signed()
}
fn sending_back() -> Operation<Loan> {
    Operation::new("back", may(WORK)).undoes(["approve", "change"])
}
fn closing() -> Operation<Loan> {
    Operation::new("close", may(WORK))
        .when(Loan::state.is("asked".to_owned()), "loan_not_asked")
        .signed()
}
fn adding_papers() -> Operation<Loan> {
    Operation::new("papers", may(WORK)).takes_files(PAPERS)
}

#[derive(Deserialize, Schema)]
struct LoanInput {
    amount: i64,
}
async fn change(_: &Tx, loan: &mut Loan, said: LoanInput) -> Result<()> {
    loan.amount = said.amount;
    Ok(())
}
/// That he approved it is all there is to it: nothing of the loan itself becomes another.
async fn approve(_: &Tx, _: &mut Loan) -> Result<()> {
    Ok(())
}
async fn send_back(_: &Tx, loan: &mut Loan) -> Result<()> {
    loan.state = "asked".to_owned();
    Ok(())
}
#[derive(Deserialize, Schema)]
struct LoanClosed {
    fails: bool,
}
async fn close(tx: &Tx, loan: &mut Loan, said: LoanClosed) -> Result<()> {
    loan.state = "closed".to_owned();
    tx.save(loan).await?;
    check(!said.fails, "loan_not_asked")
}
#[derive(Deserialize, Schema)]
struct LoanPaper {
    file: Id<File>,
}
async fn add_paper(tx: &Tx, loan: &mut Loan, paper: LoanPaper) -> Result<()> {
    tx.attach(loan, &[paper.file]).await
}
async fn take_paper(tx: Tx, Path(id): Path<Id<Loan>>, Json(paper): Json<LoanPaper>) -> Result<()> {
    let loan = tx.lock(id, adding_papers()).await?;
    tx.detach(&loan, &[paper.file]).await?;
    tx.unchanged(&loan)
}
async fn make(tx: Tx) -> Result<Created<Loan>> {
    let office_id: Uuid = NORTH.parse().unwrap();
    tx.require(WORK, OFFICE.at(office_id))?;
    let loan = Loan {
        id: tx.new_id(),
        office_id,
        state: "asked".to_owned(),
        amount: 0,
        note: String::new(),
    };
    tx.insert(&loan).await?;
    Ok(Created(loan))
}
/// The same as code reads it.
async fn done(db: Reader, Path(id): Path<Id<Loan>>) -> Result<Json<Value>> {
    let mut done = db.done(&[id]).await?;
    Ok(Json(serde_json::to_value(done.remove(&id))?))
}

fn loans() -> App {
    let loans = Module::new("loans")
        .place(OFFICE)
        .resource::<Loan>()
        .role(BANKER)
        .routes([
            list(
                "/api/loans",
                SIGNED_IN,
                Listing::<Loan>::new().can(["approve"]),
            ),
            get(
                "/api/loans/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Loan>>| db.open(id).await.map(Json),
            ),
            get("/api/loans/{id}/done", SIGNED_IN, done),
            post("/api/loans", WORK, make),
            operation("/api/loans/{id}", changing, change),
            operation("/api/loans/{id}", approving, approve),
            operation("/api/loans/{id}", sending_back, send_back),
            operation("/api/loans/{id}", adding_papers, add_paper),
            operation("/api/loans/{id}", closing, close),
            post("/api/loans/{id}/no-papers", SIGNED_IN, take_paper).does(adding_papers()),
        ]);
    App::new("loans", "0.1.0")
        .migrations(migrations!("through"))
        .module(loans)
        .files(|files| files.largest = 1000)
}

async fn banker(app: &TestApp, name: &str) -> (Client, String) {
    let who = app.person(name).await;
    let account = who.account().await;
    app.grant(&account, "banker", Some(("office", NORTH))).await;
    (who, account)
}
async fn made(who: &Client) -> String {
    let made = who.post("/api/loans", json!({})).await.ok();
    format!("/api/loans/{}", made["id"].as_str().unwrap())
}

#[tokio::test]
async fn who_did_a_step_and_when_is_told_until_it_comes_to_nothing() {
    let app = TestApp::start(loans(), &[]).await;
    let ((ann, ann_id), (bob, bob_id)) = (banker(&app, "ann").await, banker(&app, "bob").await);
    let at = made(&ann).await;
    let changed = ann.put(&at, json!({"amount": 5})).await.ok();
    assert_eq!(
        (&changed["amount"], &changed["done"]),
        (&json!(5), &json!([]))
    );

    let approved = bob.post(&format!("{at}/approve"), json!({})).await.ok();
    let first = approved["done"][0].clone();
    assert_eq!(first["name"], "approve");
    assert_eq!(first["account_id"], *bob_id);
    assert_eq!(first["at"], json!(app.now()));
    assert!(first.get("acting_id").is_none(), "{first}");
    assert_eq!(ann.get(&format!("{at}/done")).await.ok(), json!([first]));

    // Whoever stands in for another did it by the right of that one; the last time counts.
    let cat = app.person("cat").await;
    let cat_id = cat.account().await;
    let until = json!({"until": day(&app, 1)});
    stands_in(&bob, &cat, &["banker"], until).await;
    app.later(SignedDuration::from_mins(5));
    let again = cat.post(&format!("{at}/approve"), json!({})).await.ok();
    let by = json!({"name": "approve", "account_id": bob_id, "acting_id": cat_id, "at": app.now()});
    assert_eq!(again["done"], json!([by]));

    // Ann changed it, so she does not approve it; sent back, what was done before is as if it had not been.
    let approve = format!("{at}/approve");
    let no = ann.post(&approve, json!({})).await;
    no.refused(403, "done_by_the_same");
    let back = bob.post(&format!("{at}/back"), json!({})).await.ok();
    assert_eq!(back["done"], json!([]));
    let hers = ann.post(&approve, json!({})).await.ok();
    assert_eq!(hers["done"][0]["account_id"], *ann_id);
}

#[tokio::test]
async fn a_list_tells_of_each_what_he_can_do_with_it_where_he_asks() {
    let app = TestApp::start(loans(), &[]).await;
    let ((ann, _), (bob, _)) = (banker(&app, "ann").await, banker(&app, "bob").await);
    let full = made(&ann).await;
    made(&ann).await;
    ann.put(&full, json!({"amount": 5})).await.ok();
    for who in [&ann, &bob] {
        let all = who.get("/api/loans?tells=can").await.ok();
        assert_eq!(all["data"].as_array().unwrap().len(), 2);
        for one in all["data"].as_array().unwrap() {
            let its = format!("/api/loans/{}", one["id"].as_str().unwrap());
            let mut can = who.get(&its).await.ok()["can"].take();
            can.as_array_mut()
                .unwrap()
                .retain(|one| one["name"] == "approve");
            assert_eq!(one["can"], can, "{one}");
        }
    }
    let plain = ann.get("/api/loans").await.ok();
    assert!(plain["data"][0].get("can").is_none());
    let to_approve = bob.get("/api/loans?can=approve").await.ok();
    assert_eq!(to_approve["data"].as_array().unwrap().len(), 1);
    let id = to_approve["data"][0]["id"].as_str().unwrap();
    assert!(full.ends_with(id));
}

#[tokio::test]
async fn a_page_is_told_which_files_an_operation_takes_and_the_history_of_them() {
    let app = TestApp::start(loans(), &[]).await;
    let (ann, _) = banker(&app, "ann").await;
    let at = made(&ann).await;
    let opened = ann.get(&at).await.ok();
    let can = opened["can"].as_array().unwrap().iter();
    let papers = can.clone().find(|one| one["name"] == "papers").unwrap();
    assert_eq!(papers["takes"], json!({"types": PAPERS, "largest": 1000}));
    assert_eq!(can.filter(|one| one.get("takes").is_some()).count(), 1);

    let sent = async |name: &str, bytes: &[u8]| {
        let sent = ann.upload(name, bytes.to_vec()).await.ok();
        json!({"id": sent["id"], "name": sent["name"]})
    };
    let note = sent("note.pdf", b"%PDF-1.7\n%%EOF\n").await;
    let picture = sent("tea.png", crate::picture::PIXEL).await;
    let add = format!("{at}/papers");
    let no = ann.post(&add, json!({"file": picture["id"]})).await;
    no.refused(422, "file_type_not_allowed");
    ann.post(&add, json!({"file": note["id"]})).await.ok();
    let take = format!("{at}/no-papers");
    ann.post(&take, json!({"file": note["id"]})).await.ok();

    let id = at.rsplit('/').next().unwrap();
    let history = ann
        .get(&format!("/api/history?kind=loan&record_id={id}"))
        .await;
    let history = history.ok()["data"].take();
    let files = history.as_array().unwrap().iter();
    let files: Vec<_> = files
        .map(|one| &one["changes"]["parts.roka_files.file"])
        .filter(|one| !one.is_null())
        .collect();
    let it = json!([note]);
    assert_eq!(
        files,
        [
            &json!({"removed": it, "added": []}),
            &json!({"removed": [], "added": it})
        ]
    );
}

#[tokio::test]
async fn of_a_step_done_before_the_time_was_kept_nobody_is_told_a_wrong_one() {
    let app = TestApp::start(loans(), &[]).await;
    let ((ann, ann_id), (bob, _)) = (banker(&app, "ann").await, banker(&app, "bob").await);
    let at = made(&bob).await;
    // As it was kept then: who, and nothing of when.
    let before = "WITH said AS MATERIALIZED (SELECT roka.step_was_done('loan', $1, 'approve', $2)) SELECT count(*)::text FROM said";
    let id: Uuid = at.rsplit('/').next().unwrap().parse().unwrap();
    let her: Uuid = ann_id.parse().unwrap();
    app.sql::<String>(before, &[&id, &her]).await;
    assert_eq!(ann.get(&at).await.ok()["done"], json!([]));
    // It holds her back from the other step all the same.
    let no = ann.put(&at, json!({"amount": 5})).await;
    no.refused(403, "done_by_the_same");
    bob.put(&at, json!({"amount": 5})).await.ok();
}

/// What was done before two steps were kept apart is taken from the audit by a migration, and goes along when a step gets another name.
#[tokio::test]
async fn who_did_a_step_is_taken_from_the_audit() {
    let app = TestApp::start(loans(), &[]).await;
    let ((ann, _), (bob, _)) = (banker(&app, "ann").await, banker(&app, "bob").await);
    let cat = app.person("cat").await;
    let until = json!({"until": day(&app, 1)});
    stands_in(&bob, &cat, &["banker"], until).await;
    let at = made(&ann).await;
    ann.put(&at, json!({"amount": 5})).await.ok();
    let approve = format!("{at}/approve");
    let told = cat.post(&approve, json!({})).await.ok()["done"].take();
    assert_eq!(told.as_array().unwrap().len(), 1);

    let gone = "WITH gone AS (DELETE FROM roka.step RETURNING 1) SELECT count(*) FROM gone";
    app.sql::<i64>(gone, &[]).await;
    assert_eq!(ann.get(&at).await.ok()["done"], json!([]));
    let taken = "SELECT roka.steps_from_audit('loan', 'loans.loan.approve', 'approve')";
    assert_eq!(app.sql::<i64>(taken, &[]).await, [2], "he and who did it");
    assert_eq!(app.sql::<i64>(taken, &[]).await, [0]);
    assert_eq!(ann.get(&at).await.ok()["done"], told);
    let change = json!({"amount": 6});
    for one in [&bob, &cat] {
        let no = one.put(&at, change.clone()).await;
        no.refused(403, "done_by_the_same");
    }

    let renamed = "SELECT roka.rename_step('loan', 'approve', 'close')";
    assert_eq!(app.sql::<i64>(renamed, &[]).await, [2]);
    assert_eq!(bob.get(&at).await.ok()["done"][0]["name"], "close");
    bob.put(&at, change).await.ok();
}

#[tokio::test]
async fn an_operation_at_its_address_is_done_once_and_whole_or_not_at_all() {
    let app = TestApp::start(loans(), &[]).await;
    let ((ann, _), (bob, bob_id)) = (banker(&app, "ann").await, banker(&app, "bob").await);
    let at = made(&ann).await;
    ann.put(&at, json!({"amount": 5})).await.ok();
    // Two at one moment: whoever comes second finds it done.
    let close = format!("{at}/close");
    let (one, other) = tokio::join!(
        bob.post(&close, json!({"fails": false})),
        ann.post(&close, json!({"fails": false}))
    );
    let mut both = [one.status, other.status];
    both.sort_unstable();
    assert_eq!(both, [200, 422]);
    // The same request sent again gets the same answer.
    let again = made(&ann).await;
    let close = format!("{again}/close");
    let no = bob.post(&close, json!({"fails": true})).await;
    no.refused(422, "loan_not_asked");
    let opened = bob.get(&again).await.ok();
    assert_eq!(
        (&opened["state"], &opened["done"]),
        (&json!("asked"), &json!([]))
    );
    let first = bob
        .post_with_key(&close, json!({"fails": false}), "k1")
        .await;
    let second = bob
        .post_with_key(&close, json!({"fails": false}), "k1")
        .await;
    let first = first.ok();
    assert_eq!(first, second.ok());
    assert_eq!(first["done"][0]["account_id"], *bob_id);
    let n = "SELECT count(*) FROM roka.audit WHERE action = 'loans.loan.close' AND outcome = 'done' AND record_id = $1";
    let id: Uuid = again.rsplit('/').next().unwrap().parse().unwrap();
    assert_eq!(app.sql::<i64>(n, &[&id]).await, [1]);
    // Who may not is not let in at the door; who may elsewhere is not told that it is there.
    let cat = app.person("cat").await;
    cat.post(&close, json!({"fails": false}))
        .await
        .refused(403, "not_allowed");
    app.grant(
        &cat.account().await,
        "banker",
        Some(("office", crate::stand_in::SOUTH)),
    )
    .await;
    cat.post(&close, json!({"fails": false}))
        .await
        .refused(404, "not_found");
}
