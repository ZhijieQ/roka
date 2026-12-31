#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::future::BoxFuture;
use roka::{notices::Channel, prelude::*};
use roka_testing::{Client, TestApp};

use crate::none_begins;
use uuid::Uuid;

use crate::stand_in::{NORTH, OFFICE, SOUTH, day, stands_in};

const LOOK: Permission = Permission::new("loans.look", "See loans").in_places(&[OFFICE]);
const WORK: Permission = Permission::new("loans.work", "Make and approve").in_places(&[OFFICE]);
const LEAD: Permission = Permission::new("loans.lead", "Lead").in_places(&[OFFICE]);
const NOTES: Permission = Permission::new("loans.notes", "Read the notes").in_places(&[OFFICE]);
const BANKER: Role = Role::new("banker", "Banker", &[LOOK, WORK]);
const BOSS: Role = Role::new("boss", "Boss", &[LOOK, LEAD, NOTES]);
const BLIND: Role = Role::new("blind", "Blind", &[WORK]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Loan {
    id: Id<Loan>,
    owner_id: Option<Id<Account>>,
    office_id: Uuid,
    state: String,
    amount: i64,
    note: String,
    pay_by: Option<Timestamp>,
}
impl Resource for Loan {
    const NAME: &'static str = "loan";
    const TABLE: &'static str = "through.loan";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Loan::owner_id.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![OFFICE.in_column(Loan::office_id)]
    }
    fn visible() -> Rule<Self> {
        may(LOOK).or(owned())
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![covered(Loan::note, may(NOTES))]
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![approving()]
    }
    fn apart() -> &'static [(&'static str, &'static str)] {
        &[(MADE, "approve")]
    }
}

/// Somebody whose word on a loan is asked for.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Word {
    loan_id: Id<Loan>,
    account_id: Id<Account>,
    given: bool,
}
impl Part for Word {
    const TABLE: &'static str = "through.loan_word";
    const OF: &'static str = "loan_id";
    const ORDER_BY: &'static str = "account_id";
    type Of = Loan;
}

fn approving() -> Operation<Loan> {
    Operation::new("approve", may(WORK)).when(asked(), "loan_not_asked")
}
fn asked() -> Rule<Loan> {
    Loan::state.is("asked".to_owned())
}

/// For whom one is made, and what becomes of it.
#[derive(Default, Deserialize, Schema)]
#[serde(default)]
struct Make {
    owner_id: Option<Id<Account>>,
    south: bool,
    note: String,
    pay_by: Option<Timestamp>,
    fails: bool,
}

async fn make(tx: Tx, Json(input): Json<Make>) -> Result<Created<Loan>> {
    let office: Uuid = if input.south { SOUTH } else { NORTH }.parse().unwrap();
    tx.require(WORK, OFFICE.at(office))?;
    let it = Loan {
        id: tx.new_id(),
        owner_id: input.owner_id,
        office_id: office,
        state: "asked".to_owned(),
        amount: 1,
        note: input.note,
        pay_by: input.pay_by,
    };
    tx.insert(&it).await?;
    if input.fails {
        return Err(refuse("no_loan"));
    }
    Ok(Created(it))
}
async fn approve(tx: Tx, Path(id): Path<Id<Loan>>) -> Result<()> {
    let mut it = tx.lock(id, approving()).await?;
    it.state = "approved".to_owned();
    tx.save(&mut it).await
}
async fn tell(tx: Tx) -> Result<()> {
    tx.notify(
        tx.account()?,
        Notice::words("loan.waits", json!({"note": ""})),
    )
}

fn loans() -> Module {
    Module::new("loans")
        .place(OFFICE)
        .resource::<Loan>()
        .part::<Word>()
        .role(BANKER)
        .role(BOSS)
        .role(BLIND)
        .routes([
            post("/api/loans", SIGNED_IN, make).refuses(&["no_loan"]),
            post("/api/loans/{id}/approve", SIGNED_IN, approve),
            post("/api/tell", SIGNED_IN, tell),
        ])
}
fn waits() -> Reminder<Loan> {
    Reminder::new("loan.waits", asked(), approving())
        .with(|loan| json!({"note": loan.note}))
        .link(|loan| format!("/loans/{}", loan.id))
}
const WORDS: &str = r#"{
    "loan.waits": {"en": "A loan is to be approved: {note}"},
    "loan.late": {"en": "Your loan is to be paid back"},
    "loan.word": {"en": "Your word on a loan is asked for"}
}"#;

pub(crate) type Said = Mutex<Vec<(Id<Account>, String)>>;
#[derive(Default)]
pub(crate) struct Paper(pub(crate) Said);
impl Channel for Paper {
    fn name(&self) -> &'static str {
        "paper"
    }
    fn reaches<'a>(&'a self, _: &'a Reader, _: Id<Account>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async { Ok(true) })
    }
    fn send(&self, _: &Tx, to: Id<Account>, text: &str, _: Option<&str>) -> Result<()> {
        self.0.lock().unwrap().push((to, text.to_owned()));
        Ok(())
    }
}

fn system(loans: Module) -> App {
    App::new("loans", "0.1.0")
        .migrations(migrations!("through"))
        .module(loans)
        .words(WORDS)
}

struct Bank {
    app: TestApp,
    paper: Arc<Paper>,
}
impl Bank {
    async fn with(loans: Module) -> Self {
        let paper = Arc::new(Paper::default());
        let app = TestApp::start(system(loans).channel(paper.clone()), &[]).await;
        Self { app, paper }
    }
    async fn person(&self, name: &str, role: &str) -> Client {
        let who = self.app.person(name).await;
        let account = who.account().await;
        self.app
            .grant(&account, role, Some(("office", NORTH)))
            .await;
        who
    }
    async fn on_paper(&self, name: &str, role: &str) -> Client {
        let who = self.person(name, role).await;
        let chosen = json!({"chosen": [{"kind": "loan.waits", "channel": "paper"}]});
        who.put("/api/me/notices/choices", chosen).await.ok();
        who
    }
    async fn after(&self, minutes: i64) -> Vec<(String, String)> {
        self.app.later(SignedDuration::from_mins(minutes));
        self.app.rounds().await;
        self.app.work().await;
        let all = std::mem::take(&mut *self.paper.0.lock().unwrap());
        let mut all: Vec<_> = all
            .into_iter()
            .map(|(to, text)| (to.to_string(), text))
            .collect();
        all.sort_unstable();
        all
    }
}

async fn made(by: &Client, what: Value) -> String {
    let made = by.post("/api/loans", what).await.ok();
    made["id"].as_str().unwrap().to_owned()
}
async fn approves(who: &Client, id: &str) {
    let at = format!("/api/loans/{id}/approve");
    who.post(&at, json!({})).await.ok();
}
async fn list(who: &Client) -> Vec<String> {
    let all = who.get("/api/me/reminders").await.ok();
    let all = all["data"].as_array().unwrap().iter();
    all.map(|one| one["text"].as_str().unwrap().to_owned())
        .collect()
}
fn to_be_approved(note: &str) -> String {
    format!("A loan is to be approved: {note}")
}

#[tokio::test]
async fn whoever_may_is_reminded_for_as_long_as_it_is_so() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let (ann, ben) = (
        bank.person("ann", "banker").await,
        bank.person("ben", "banker").await,
    );
    let one = made(&ann, json!({})).await;
    let shown = ben.get("/api/me/reminders").await.ok();
    assert_eq!(shown["data"].as_array().unwrap().len(), 1, "{shown}");
    assert_eq!(shown["more"], false);
    let its = &shown["data"][0];
    assert_eq!(
        (&its["kind"], &its["record_id"]),
        (&json!("loan.waits"), &json!(one))
    );
    assert_eq!(its["link"], json!(format!("/loans/{one}")));
    assert!(list(&ann).await.is_empty());
    approves(&ben, &one).await;
    assert!(list(&ben).await.is_empty());
    ann.post("/api/loans", json!({"fails": true}))
        .await
        .refused(422, "no_loan");
    assert!(list(&ben).await.is_empty());
}

#[tokio::test]
async fn who_takes_over_has_it_and_who_did_has_it_no_more() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let (ben, cid, dan) = (
        bank.person("ben", "banker").await,
        bank.app.person("cid").await,
        bank.app.person("dan").await,
    );
    let admin = bank.app.admin().await;
    made(admin, json!({})).await;
    assert!(list(&cid).await.is_empty());
    let until = json!({"until": day(&bank.app, 1)});
    stands_in(&ben, &cid, &["banker"], until).await;
    assert_eq!(list(&cid).await.len(), 1);
    bank.app.revoke(&ben.account().await, "banker").await;
    let north = Some(("office", NORTH));
    bank.app.grant(&dan.account().await, "banker", north).await;
    assert!(list(&ben).await.is_empty() && list(&cid).await.is_empty());
    assert_eq!(list(&dan).await.len(), 1);
}

#[tokio::test]
async fn nothing_shows_through_of_what_he_does_not_see() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let (ben, blind) = (
        bank.on_paper("ben", "banker").await,
        bank.on_paper("blind", "blind").await,
    );
    let admin = bank.app.admin().await;
    made(admin, json!({"south": true, "note": "of the south"})).await;
    made(admin, json!({"note": "a secret"})).await;
    let his = list(&ben).await;
    assert!(his.len() == 1 && !his[0].contains("secret"), "{his:?}");
    assert!(list(&blind).await.is_empty());
    let out = bank.after(1).await;
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0], (ben.account().await, his[0].clone()));
}

#[tokio::test]
async fn time_alone_brings_it_and_his_own_is_his() {
    let late = Reminder::new("loan.late", Loan::pay_by.has_passed(), owned());
    let bank = Bank::with(loans().reminder(late)).await;
    let (ann, ben) = (bank.app.person("ann").await, bank.app.person("ben").await);
    let admin = bank.app.admin().await;
    let due = json!({"owner_id": ann.account().await, "pay_by": day(&bank.app, 1)});
    made(admin, due).await;
    assert!(list(&ann).await.is_empty());
    bank.app.later(SignedDuration::from_hours(25));
    assert_eq!(list(&ann).await, ["Your loan is to be paid back"]);
    assert!(list(&ben).await.is_empty());
}

#[tokio::test]
async fn whoever_a_row_of_it_names_is_reminded_and_told_outside() {
    let his = Word::account_id.is_caller().and(Word::given.is(false));
    let word = Reminder::new("loan.word", asked(), having(his));
    let bank = Bank::with(loans().reminder(word)).await;
    let ann = bank.person("ann", "banker").await;
    let (eve, bob) = (
        bank.person("eve", "boss").await,
        bank.person("bob", "boss").await,
    );
    for boss in [&eve, &bob] {
        let chosen = json!({"chosen": [{"kind": "loan.word", "channel": "paper"}]});
        boss.put("/api/me/notices/choices", chosen).await.ok();
    }
    let loan = made(&ann, json!({})).await;
    assert!(bank.after(1).await.is_empty(), "nobody is asked yet");
    let asks = "INSERT INTO through.loan_word (loan_id, account_id) VALUES ($1::text::uuid, $2::text::uuid) RETURNING 1";
    bank.app
        .sql::<i32>(asks, &[&loan, &eve.account().await])
        .await;
    assert_eq!(list(&eve).await, ["Your word on a loan is asked for"]);
    assert!(list(&bob).await.is_empty() && list(&ann).await.is_empty());
    let second = made(&ann, json!({})).await;
    bank.app
        .sql::<i32>(asks, &[&second, &bob.account().await])
        .await;
    let out = bank.after(1).await;
    let said = "Your word on a loan is asked for".to_owned();
    assert_eq!(
        out,
        [(bob.account().await, said)],
        "the first was told of before eve was asked"
    );
    bank.app
        .sql::<i32>("UPDATE through.loan_word SET given = true RETURNING 1", &[])
        .await;
    assert!(list(&eve).await.is_empty() && list(&bob).await.is_empty());
}

#[tokio::test]
async fn outside_it_is_said_once_and_again_only_after_so_long() {
    let daily = waits().again(Length::Time(SignedDuration::from_hours(24)));
    let bank = Bank::with(loans().reminder(daily)).await;
    let (ann, ben, cid) = (
        bank.on_paper("ann", "banker").await,
        bank.on_paper("ben", "banker").await,
        bank.person("cid", "banker").await,
    );
    let one = made(&ann, json!({})).await;
    let out = bank.after(1).await;
    assert_eq!(out.len(), 1, "ann made it, and cid wants no paper: {out:?}");
    assert_eq!(out[0].0, ben.account().await);
    assert!(bank.after(1).await.is_empty() && bank.after(60).await.is_empty());
    assert_eq!(list(&ben).await.len(), 1);
    assert_eq!(ben.get("/api/me/notices").await.ok()["unread"], 0);
    for _ in 0..21 {
        made(&ann, json!({})).await;
    }
    let out = bank.after(1).await;
    assert_eq!(out.len(), 1, "{out:?}");
    let said = &out[0].1;
    assert!(
        said.starts_with("21 of the same kind wait for you:")
            && said.ends_with("and 1 more, in your list"),
        "{said}"
    );
    approves(&cid, &one).await;
    assert!(bank.after(23 * 60).await.is_empty());
    let out = bank.after(60).await;
    assert!(out.len() == 1 && out[0].1.starts_with("21 of"), "{out:?}");
}

#[tokio::test]
async fn what_nobody_did_for_long_others_are_reminded_of_too() {
    let raised = waits().after(Length::Time(SignedDuration::from_hours(48)), may(LEAD));
    let bank = Bank::with(loans().reminder(raised)).await;
    let (ann, ben, eve) = (
        bank.person("ann", "banker").await,
        bank.on_paper("ben", "banker").await,
        bank.on_paper("eve", "boss").await,
    );
    let one = made(&ann, json!({"note": "for a roof"})).await;
    assert_eq!(bank.after(1).await.len(), 1);
    assert!(bank.after(47 * 60).await.is_empty() && list(&eve).await.is_empty());
    let out = bank.after(60).await;
    assert_eq!(out, [(eve.account().await, to_be_approved("for a roof"))]);
    assert_eq!((list(&eve).await.len(), list(&ben).await.len()), (1, 1));
    assert!(bank.after(60).await.is_empty());
    approves(&ben, &one).await;
    assert!(list(&eve).await.is_empty());
}

#[tokio::test]
async fn others_are_told_too_and_the_first_miss_nothing_by_it() {
    let hours = |n| Length::Time(SignedDuration::from_hours(n));
    let raised = waits().again(hours(24)).after(hours(48), may(LEAD));
    let bank = Bank::with(loans().reminder(raised)).await;
    let (ann, ben, eve) = (
        bank.person("ann", "banker").await,
        bank.on_paper("ben", "banker").await,
        bank.on_paper("eve", "boss").await,
    );
    made(&ann, json!({})).await;
    let mut both = [ben.account().await, eve.account().await];
    both.sort_unstable();
    let to = |out: Vec<(String, String)>| out.into_iter().map(|(to, _)| to).collect::<Vec<_>>();
    assert_eq!(to(bank.after(1).await), [ben.account().await]);
    assert_eq!(to(bank.after(24 * 60 + 1).await), [ben.account().await]);
    assert_eq!(to(bank.after(24 * 60 - 1).await), both);
    assert!(bank.after(23 * 60).await.is_empty());
    assert_eq!(to(bank.after(60).await), both);
}

#[tokio::test]
async fn what_was_done_at_night_is_not_told_in_the_morning_and_the_rest_once() {
    let hourly = waits().again(Length::Time(SignedDuration::from_hours(1)));
    let bank = Bank::with(loans().reminder(hourly)).await;
    let (ann, ben, cid) = (
        bank.person("ann", "banker").await,
        bank.on_paper("ben", "banker").await,
        bank.person("cid", "banker").await,
    );
    let quiet = json!({"starts": "08:00", "ends": "14:00", "zone": "UTC"});
    ben.put("/api/me/notices/quiet", quiet).await.ok();
    let his = ben.account().await;
    let north = Some(("office", NORTH));
    bank.app.grant(&his, "boss", north).await;
    let one = made(&ann, json!({})).await;
    made(&ann, json!({"note": "for a roof"})).await;
    for _ in 0..4 {
        assert!(bank.after(61).await.is_empty());
    }
    approves(&cid, &one).await;
    let sql = "UPDATE through.loan SET note = 'for a house' WHERE note = 'for a roof' RETURNING 1";
    assert_eq!(bank.app.sql::<i32>(sql, &[]).await, [1]);
    let out = bank.after(60).await;
    assert_eq!(out, [(his, to_be_approved("for a house"))]);
}

#[tokio::test]
async fn the_list_follows_while_it_is_open() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let (ann, ben) = (
        bank.person("ann", "banker").await,
        bank.person("ben", "banker").await,
    );
    let mut open = ben.live("/api/me/reminders").await;
    let mut many = async |n: usize| {
        let soon = Duration::from_secs(5);
        while open.next(soon).await.unwrap()["data"]
            .as_array()
            .unwrap()
            .len()
            != n
        {}
    };
    many(0).await;
    let one = made(&ann, json!({})).await;
    many(1).await;
    approves(&ben, &one).await;
    many(0).await;
}

const KEEP: Permission = Permission::new("halls.keep", "Keep the halls");
const PORTER: Role = Role::new("porter", "Porter", &[KEEP]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hall {
    id: Id<Hall>,
    within_id: Option<Id<Hall>>,
    name: String,
}
impl Resource for Hall {
    const NAME: &'static str = "hall";
    const TABLE: &'static str = "through.hall";
    fn visible() -> Rule<Self> {
        may(KEEP)
    }
    fn label() -> Option<Label<Self>> {
        Some(Hall::name.into())
    }
}

#[tokio::test]
async fn what_it_names_is_looked_up_when_it_is_said() {
    let hall = |note: &str| Id::<Hall>::new(note.parse().unwrap_or_default());
    let names = waits().with(move |loan| json!({"note": Text::called(hall(&loan.note))}));
    let loans = loans().resource::<Hall>().role(PORTER).reminder(names);
    let bank = Bank::with(loans).await;
    let (ann, ben) = (
        bank.person("ann", "banker").await,
        bank.on_paper("ben", "banker").await,
    );
    let his = ben.account().await;
    let north = Some(("office", NORTH));
    bank.app.grant(&his, "boss", north).await;
    let quiet = json!({"starts": "08:00", "ends": "14:00", "zone": "UTC"});
    ben.put("/api/me/notices/quiet", quiet).await.ok();
    let sql = "INSERT INTO through.hall SELECT gen_random_uuid(), NULL, name FROM unnest($1::text[]) AS name RETURNING id::text";
    let halls = bank.app.sql::<String>(sql, &[&vec!["east", "west"]]).await;
    made(&ann, json!({"note": halls[0]})).await;
    assert!(bank.after(1).await.is_empty());
    assert_eq!(list(&ben).await, [to_be_approved("east")]);
    let sql = "UPDATE through.loan SET note = $1 RETURNING 1";
    assert_eq!(bank.app.sql::<i32>(sql, &[&halls[1]]).await, [1]);
    let out = bank.after(6 * 60).await;
    assert_eq!(out, [(his, to_be_approved("west"))]);
}

#[tokio::test]
async fn only_what_has_changed_is_looked_for_again_while_it_is_open() {
    static SAID: AtomicUsize = AtomicUsize::new(0);
    let shut = Reminder::new("hall.shut", Hall::name.is("shut".to_owned()), may(KEEP));
    let shut = shut.with(|_| {
        SAID.fetch_add(1, Ordering::Relaxed);
        json!({})
    });
    let halls = Module::new("halls")
        .resource::<Hall>()
        .role(PORTER)
        .reminder(shut);
    let app = system(loans().reminder(waits()))
        .module(halls)
        .words(r#"{"hall.shut": {"en": "A hall is shut"}}"#);
    let app = TestApp::start(app, &[]).await;
    let sql = "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'shut') RETURNING 1";
    assert_eq!(app.sql::<i32>(sql, &[]).await, [1]);
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let (hers, his) = (ann.account().await, ben.account().await);
    app.grant(&hers, "banker", Some(("office", NORTH))).await;
    app.grant(&his, "porter", None).await;
    app.grant(&his, "banker", Some(("office", NORTH))).await;
    app.hears(&app).await;
    let mut open = ben.live("/api/me/reminders").await;
    let mut kinds = async || {
        let all = open.next(Duration::from_secs(5)).await.unwrap();
        let all = all["data"].as_array().unwrap().clone();
        all.iter()
            .map(|one| one["kind"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds().await, ["hall.shut"]);
    let before = SAID.load(Ordering::Relaxed);
    made(&ann, json!({})).await;
    assert_eq!(kinds().await, ["hall.shut", "loan.waits"]);
    assert_eq!(SAID.load(Ordering::Relaxed), before);
}

#[tokio::test]
async fn the_list_of_who_may_nothing_begins_once_he_may() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let (ann, dan) = (
        bank.person("ann", "banker").await,
        bank.person("dan", "banker").await,
    );
    let ben = bank.app.person("ben").await;
    made(&ann, json!({})).await;
    let mut open = ben.live("/api/me/reminders").await;
    let soon = Duration::from_secs(5);
    let mut many = async || {
        open.next(soon).await.unwrap()["data"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(many().await, 0);
    let his = ben.account().await;
    bank.app
        .grant(&his, "banker", Some(("office", NORTH)))
        .await;
    assert_eq!(many().await, 1);
    made(&ann, json!({})).await;
    assert_eq!(many().await, 2);
    bank.app.revoke(&his, "banker").await;
    assert_eq!(many().await, 0);
    stands_in(&dan, &ben, &["banker"], json!({"until": day(&bank.app, 1)})).await;
    assert_eq!(many().await, 2);
}

#[tokio::test]
async fn it_is_told_by_itself_alone() {
    let bank = Bank::with(loans().reminder(waits())).await;
    let ann = bank.app.person("ann").await;
    assert_eq!(ann.post("/api/tell", json!({})).await.status, 500);
}

#[tokio::test]
async fn a_reminder_that_could_remind_nobody_rightly_does_not_start() {
    fn with(name: &'static str, rule: Rule<Loan>, whom: impl Into<Operation<Loan>>) -> App {
        system(loans().reminder(Reminder::new(name, rule, whom)))
    }
    let his = "the reminder loan.waits: its condition asks who is calling";
    none_begins([
        (with("loan.waits", asked().and(owned()), approving()), his),
        (
            with("loan.waits", asked().and(not(owned())), approving()),
            his,
        ),
        (
            with("loan.waits", asked(), anyone()),
            "the reminder loan.waits: it is for whom a rule lets that asks for no permission",
        ),
        (
            with("loan.unsaid", asked(), approving()),
            "nothing is said of what these remind of: loan.unsaid",
        ),
    ])
    .await;
}
