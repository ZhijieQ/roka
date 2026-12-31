#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::atomic::{AtomicBool, Ordering};

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

use crate::none_begins;

const LOOK: Permission = Permission::new("bills.look", "See bills and crates");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Open,
    Paid,
    Closed,
    Stuck,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Bill {
    id: Id<Bill>,
    owed: i64,
    state: State,
    /// Why it is stuck.
    told: Option<String>,
    /// So often it became paid.
    paid: i64,
}
impl Resource for Bill {
    const NAME: &'static str = "bill";
    const TABLE: &'static str = "through.bill";
    fn visible() -> Rule<Self> {
        may(LOOK)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Record)]
#[schema(name = "BillLine")]
struct Line {
    bill_id: Id<Bill>,
    nth: i32,
    done: bool,
}
impl Part for Line {
    const TABLE: &'static str = "through.bill_line";
    const OF: &'static str = "bill_id";
    const ORDER_BY: &'static str = "nth";
    const KEY: &'static [&'static str] = &["nth"];
    type Of = Bill;
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Payment {
    id: Id<Payment>,
    bill_id: Id<Bill>,
    amount: i64,
}
impl Resource for Payment {
    const NAME: &'static str = "payment";
    const TABLE: &'static str = "through.payment";
    fn visible() -> Rule<Self> {
        may(LOOK)
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Crate {
    id: Id<Crate>,
    bill_id: Id<Bill>,
    sent: i64,
    broken: bool,
}
impl Resource for Crate {
    const NAME: &'static str = "crate";
    const TABLE: &'static str = "through.crate";
    fn visible() -> Rule<Self> {
        may(LOOK)
    }
}

fn is_paid() -> Rule<Bill> {
    Rule::new(Vec::new(), |asked| {
        let of = asked.prefix;
        format!(
            "{of}owed <= (SELECT coalesce(sum(amount), 0) FROM through.payment WHERE bill_id = {of}id)"
        )
    })
}

#[derive(Default)]
struct Hangs(AtomicBool);

fn bills() -> Module {
    let paid = Whenever::new(
        "bills.paid",
        is_paid(),
        |tx: Tx, mut bill: Bill| async move {
            bill.state = State::Paid;
            bill.paid += 1;
            tx.save(&mut bill).await
        },
    )
    .by(Payment::bill_id);
    let all_done = having(Line::nth.more_than(0)).and(not(having(Line::done.is(false))));
    let closed = Whenever::new(
        "bills.closed",
        all_done.and(Bill::state.is(State::Paid)),
        |tx: Tx, mut bill: Bill| async move {
            bill.state = State::Closed;
            tx.save(&mut bill).await
        },
    );
    Module::new("bills")
        .permissions(&[LOOK])
        .resource::<Bill>()
        .resource::<Payment>()
        .part::<Line>()
        .whenever(paid)
        .whenever(closed)
        .routes([
            post("/api/bills", SIGNED_IN, bill),
            put("/api/bills/{id}/lines", SIGNED_IN, lines),
            post("/api/bills/{id}/payments", SIGNED_IN, pay),
            post("/api/payments/{id}/move", SIGNED_IN, moves),
            delete("/api/payments/{id}", SIGNED_IN, undo),
            get("/api/bills/{id}", LOOK, seen),
            post("/api/pay-all", SIGNED_IN, pay_all),
        ])
}
async fn pay_all(tx: Tx, Json(all): Json<Vec<Id<Bill>>>) -> Result<()> {
    for bill_id in all {
        tx.insert(&Payment {
            id: tx.new_id(),
            bill_id,
            amount: 100,
        })
        .await?;
    }
    Ok(())
}

async fn send(tx: Tx, bill: Bill) -> Result<()> {
    let its = Crate::bill_id.is(bill.id);
    let mut crates: Vec<Crate> = tx
        .unchecked("the crates of a paid bill")
        .lock_all(its)
        .await?;
    for one in &mut crates {
        one.sent += 1;
    }
    tx.save_all(&mut crates).await?;
    tx.note("sent", crates.len());
    if tx.shared::<Hangs>()?.0.load(Ordering::Acquire) {
        std::future::pending::<()>().await;
    }
    check(crates.iter().all(|one| !one.broken), "crate_broken")
}

fn crates(stops: bool) -> Module {
    let mut goes =
        Whenever::new("crates.send", Bill::state.is(State::Paid), send).refuses(&["crate_broken"]);
    if stops {
        goes = goes.or_else(|tx: Tx, mut bill: Bill, no: Refusal| async move {
            bill.state = State::Stuck;
            bill.told = Some(no.code);
            tx.save(&mut bill).await
        });
    }
    Module::new("crates")
        .resource::<Crate>()
        .whenever(goes)
        .routes([
            post("/api/crates", SIGNED_IN, pack),
            get("/api/crates/{id}", LOOK, look),
        ])
}

#[derive(Deserialize, Schema)]
struct New {
    owed: i64,
    /// Of each whether it is done.
    lines: Vec<bool>,
}
async fn bill(tx: Tx, Json(input): Json<New>) -> Result<Created<Id<Bill>>> {
    let it = Bill {
        id: tx.new_id(),
        owed: input.owed,
        state: State::Open,
        told: None,
        paid: 0,
    };
    tx.insert(&it).await?;
    tx.insert_parts(&of(it.id, input.lines)).await?;
    Ok(Created(it.id))
}
fn of(bill_id: Id<Bill>, lines: Vec<bool>) -> Vec<Line> {
    let each = (1..).zip(lines);
    each.map(|(nth, done)| Line { bill_id, nth, done })
        .collect()
}
async fn lines(tx: Tx, Path(id): Path<Id<Bill>>, Json(all): Json<Vec<bool>>) -> Result<()> {
    let it: Bill = tx.unchecked("a test sees no bill").lock(id).await?;
    tx.unchanged(&it)?;
    tx.replace_parts(it.id, &of(it.id, all)).await
}
async fn pay(
    tx: Tx,
    Path(id): Path<Id<Bill>>,
    Json(amount): Json<i64>,
) -> Result<Created<Id<Payment>>> {
    let it = Payment {
        id: tx.new_id(),
        bill_id: id,
        amount,
    };
    tx.insert(&it).await?;
    Ok(Created(it.id))
}
async fn moves(tx: Tx, Path(id): Path<Id<Payment>>, Json(to): Json<Id<Bill>>) -> Result<()> {
    let mut it: Payment = tx.unchecked("a test sees no payment").lock(id).await?;
    it.bill_id = to;
    tx.save(&mut it).await
}
async fn undo(tx: Tx, Path(id): Path<Id<Payment>>) -> Result<()> {
    let it: Payment = tx.unchecked("a test sees no payment").lock(id).await?;
    tx.delete(&it).await
}
#[derive(Deserialize, Schema)]
struct Packs {
    bill_id: Id<Bill>,
    broken: bool,
}
async fn pack(tx: Tx, Json(input): Json<Packs>) -> Result<Created<Id<Crate>>> {
    let it = Crate {
        id: tx.new_id(),
        bill_id: input.bill_id,
        sent: 0,
        broken: input.broken,
    };
    tx.insert(&it).await?;
    Ok(Created(it.id))
}
async fn seen(db: Reader, Path(id): Path<Id<Bill>>) -> Result<Json<Bill>> {
    Ok(Json(db.find(id).await?))
}
async fn look(db: Reader, Path(id): Path<Id<Crate>>) -> Result<Json<Crate>> {
    Ok(Json(db.find(id).await?))
}

fn app(stops: bool) -> App {
    App::new("bills", "0.1.0")
        .migrations(migrations!("through"))
        .share(Hangs::default())
        .module(bills())
        .module(crates(stops))
}

async fn made(who: &Client, lines: Value, broken: bool) -> (String, String) {
    let new = json!({"owed": 100, "lines": lines});
    let id = |it: Value| it.as_str().unwrap().to_owned();
    let bill = id(who.post("/api/bills", new).await.ok());
    let packs = json!({"bill_id": bill, "broken": broken});
    let packed = id(who.post("/api/crates", packs).await.ok());
    (
        format!("/api/bills/{bill}"),
        format!("/api/crates/{packed}"),
    )
}

#[tokio::test]
async fn it_goes_on_once_whatever_made_it_so() {
    let app = TestApp::start(app(false), &[]).await;
    let boss = app.admin().await;
    let ann = app.person("ann").await;
    let (bill, packed) = made(&ann, json!([false]), false).await;
    let pay = format!("{bill}/payments");
    let stands = async || {
        let it = boss.get(&bill).await.ok();
        let sent = boss.get(&packed).await.ok()["sent"].clone();
        (it["state"].clone(), it["paid"].clone(), sent)
    };
    ann.post(&pay, json!(60)).await.ok();
    assert_eq!(stands().await, (json!("open"), json!(0), json!(0)));
    let last = ann.post(&pay, json!(40)).await.ok();
    assert_eq!(stands().await, (json!("paid"), json!(1), json!(1)));
    ann.post(&pay, json!(40)).await.ok();
    assert_eq!(stands().await, (json!("paid"), json!(1), json!(1)));
    let last = format!("/api/payments/{}", last.as_str().unwrap());
    let (other, _) = made(&ann, json!([]), false).await;
    let to = other.rsplit('/').next().unwrap();
    ann.post(&format!("{last}/move"), json!(to)).await.ok();
    ann.delete(&last).await.ok();
    assert_eq!(stands().await.1, 1);
    let other = boss.get(&other).await.ok();
    assert_eq!(
        (&other["state"], &other["paid"]),
        (&json!("open"), &json!(0))
    );
    ann.put(&format!("{bill}/lines"), json!([true])).await.ok();
    assert_eq!(stands().await.0, "closed");
    let id = bill.rsplit('/').next().unwrap();
    let why = "SELECT a.detail->>'roka.unchecked' FROM roka.audit a JOIN roka_accounts.login w USING (account_id) WHERE a.record_id::text = $1 AND a.op = 'update' AND w.value = 'ann' ORDER BY a.id";
    assert_eq!(
        app.sql::<String>(why, &[&id]).await,
        ["bills.paid", "bills.closed"]
    );
}

const LOOKER: Role = Role::new("looker", "Looks at bills", &[LOOK]);
#[tokio::test]
async fn who_holds_what_is_as_before_where_what_gave_it_was_undone() {
    async fn is_there_nobody(tx: &Tx, bill: &Bill) -> Result<bool> {
        let nobody = nobody_holds::<Bill>(LOOK, []).and(Bill::id.is(bill.id));
        let its = tx.unchecked("a test").find_all(nobody).await?;
        Ok(!its.is_empty())
    }
    let tries = |tx: Tx, bill: Bill| async move {
        let me = tx.caller().account()?;
        tx.grant(me, &LOOKER, Scope::Everything).await?;
        check(is_there_nobody(&tx, &bill).await?, "somebody_looks")
    };
    let goes = Whenever::new("lookers.tried", Bill::state.is(State::Paid), tries)
        .refuses(&["somebody_looks"])
        .or_else(|tx: Tx, mut bill: Bill, no: Refusal| async move {
            let is = is_there_nobody(&tx, &bill).await?;
            bill.state = State::Stuck;
            bill.told = Some(format!("{}: {is}", no.code));
            tx.save(&mut bill).await
        });
    let app = App::new("bills", "0.1.0")
        .migrations(migrations!("through"))
        .module(bills())
        .module(Module::new("lookers").role(LOOKER).whenever(goes));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    let new = json!({"owed": 0, "lines": []});
    let bill = ann.post("/api/bills", new).await.ok();
    let bill = format!("/api/bills/{}", bill.as_str().unwrap());
    let it = app.admin().await.get(&bill).await.ok();
    assert_eq!(it["told"], "somebody_looks: true", "{it}");
}

#[tokio::test]
async fn one_makes_the_next_hold_and_what_is_made_so_begins_at_once() {
    let app = TestApp::start(app(false), &[]).await;
    let boss = app.admin().await;
    let new = json!({"owed": 0, "lines": [true]});
    let bill = boss.post("/api/bills", new).await.ok();
    let there = boss
        .get(&format!("/api/bills/{}", bill.as_str().unwrap()))
        .await
        .ok();
    assert_eq!(
        (&there["state"], &there["paid"]),
        (&json!("closed"), &json!(1))
    );
}

#[tokio::test]
async fn of_two_who_pay_half_at_once_the_second_makes_it_paid() {
    let one = TestApp::start(app(false), &[]).await;
    let ann = one.admin().await;
    let two = one.again(app(false), &[]).await;
    let bob = two.admin().await;
    for _ in 0..12 {
        let (bill, packed) = made(ann, json!([]), false).await;
        let pay = format!("{bill}/payments");
        let (a, b) = tokio::join!(ann.post(&pay, json!(50)), bob.post(&pay, json!(50)));
        a.ok();
        b.ok();
        assert_eq!(ann.get(&bill).await.ok()["paid"], 1);
        assert_eq!(ann.get(&packed).await.ok()["sent"], 1);
    }
}

#[tokio::test]
async fn where_it_cannot_neither_side_has_changed_or_it_stops_where_it_says_why() {
    let first = TestApp::start(app(false), &[]).await;
    let boss = first.admin().await;
    let (bill, _) = made(boss, json!([]), true).await;
    let no = boss.post(&format!("{bill}/payments"), json!(100)).await;
    no.refused(422, "crate_broken");
    assert_eq!(boss.get(&bill).await.ok()["state"], "open");
    assert_eq!(
        first
            .sql::<i64>("SELECT count(*) FROM through.payment", &[])
            .await,
        [0]
    );

    let stops = TestApp::start(app(true), &[]).await;
    let boss = stops.admin().await;
    let (bill, packed) = made(boss, json!([]), true).await;
    boss.post(&format!("{bill}/payments"), json!(100))
        .await
        .ok();
    let there = boss.get(&bill).await.ok();
    assert_eq!(
        (&there["state"], &there["told"], &there["paid"]),
        (&json!("stuck"), &json!("crate_broken"), &json!(1))
    );
    assert_eq!(boss.get(&packed).await.ok()["sent"], 0);
    let said = "SELECT count(*) FROM roka.audit WHERE (kind = 'crate' AND op = 'update') OR detail ? 'sent'";
    assert_eq!(stops.sql::<i64>(said, &[]).await, [0]);
}

#[tokio::test]
async fn ended_in_the_middle_neither_side_has_changed() {
    let app = TestApp::start(app(false), &[]).await;
    let boss = app.admin().await;
    let (bill, packed) = made(boss, json!([]), false).await;
    let hangs = app.context().shared::<Hangs>().unwrap();
    hangs.0.store(true, Ordering::Release);
    let pay = format!("{bill}/payments");
    let sent = boss.post(&pay, json!(100));
    let ended = tokio::time::timeout(std::time::Duration::from_millis(500), sent).await;
    assert!(ended.is_err());
    let cut = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = current_user AND datname = current_database() AND pid <> pg_backend_pid()";
    let db = app.context().write.get().await.unwrap();
    db.batch_execute(cut).await.unwrap();
    drop(db);
    hangs.0.store(false, Ordering::Release);
    assert_eq!(boss.get(&bill).await.ok()["state"], "open");
    assert_eq!(boss.get(&packed).await.ok()["sent"], 0);
    boss.post(&pay, json!(100)).await.ok();
    assert_eq!(boss.get(&packed).await.ok()["sent"], 1);
}

#[tokio::test]
async fn a_condition_nobody_could_watch_does_not_start() {
    let with = |rule: Rule<Bill>| {
        let odd = Whenever::new("odd.one", rule, |_, _| async { Ok(()) });
        app(false).module(Module::new("odd").whenever(odd))
    };
    let late = Rule::new(Vec::new(), |asked| {
        let now = asked.params.add(asked.now);
        format!("{now} > '2027-01-01'")
    });
    none_begins([
        (
            with(may(LOOK)),
            "whenever odd.one: its condition asks who is calling or what he may",
        ),
        (
            with(late),
            "whenever odd.one: its condition asks what time it is: take a deadline",
        ),
        (
            with(is_paid()),
            "whenever odd.one: its condition looks at through.payment, whose changes it does not see: Whenever::by",
        ),
    ])
    .await;
}

#[tokio::test]
async fn what_goes_round_for_ever_is_a_mistake_that_is_told() {
    let flips = |name, from, to| {
        Whenever::new(
            name,
            Bill::state.is(from),
            move |tx: Tx, mut bill: Bill| async move {
                bill.state = to;
                tx.save(&mut bill).await
            },
        )
    };
    let odd = Module::new("odd")
        .whenever(flips("odd.shut", State::Open, State::Stuck))
        .whenever(flips("odd.open", State::Stuck, State::Open));
    let app = TestApp::start(app(false).module(odd), &[]).await;
    let new = json!({"owed": 5, "lines": []});
    assert_eq!(app.admin().await.post("/api/bills", new).await.status, 500);
}

#[tokio::test]
async fn of_many_at_once_each_is_as_it_is_alone() {
    let app = TestApp::start(app(true), &[]).await;
    let boss = app.admin().await;
    let now = async |of: &(String, String)| {
        let (bill, packed) = (boss.get(&of.0).await.ok(), boss.get(&of.1).await.ok());
        json!([bill["state"], bill["paid"], packed["sent"]])
    };
    let mut wrong = Vec::new();
    for lines in [json!([]), json!([false]), json!([true])] {
        for broken in [false, true] {
            let alone = made(boss, lines.clone(), broken).await;
            boss.post(&format!("{}/payments", alone.0), json!(100))
                .await
                .ok();
            let alone = now(&alone).await;
            let mut all = Vec::new();
            for nth in 0..15 {
                all.push((
                    made(boss, lines.clone(), (nth % 3 == 1) != broken).await,
                    (nth % 3 == 1) != broken,
                ));
            }
            let ids: Vec<&str> = all
                .iter()
                .map(|((bill, _), _)| bill.rsplit('/').next().unwrap())
                .collect();
            boss.post("/api/pay-all", json!(ids)).await.ok();
            for (of, was_broken) in &all {
                if *was_broken == broken && now(of).await != alone {
                    wrong.push(format!("{lines} {broken}: {} not {alone}", now(of).await));
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}
