#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use jiff::SignedDuration;
use roka::{
    core::{Action, Caller, Scope},
    permissions::{Because, InPlaceOf, RightsChanged, who_holds},
    prelude::*,
};
use roka_testing::{Client, TestApp};
use uuid::Uuid;

const OFFICE: Place = Place::new("office");
const NORTH: &str = "00000000-0000-0000-0000-000000000001";
const SIGN: Permission = Permission::new("papers.sign", "Sign papers").in_places(&[OFFICE]);
const READ: Permission = Permission::new("papers.read", "Read papers").in_places(&[OFFICE]);
const SIGNER: Role = Role::new("signer", "Signer", &[SIGN]);
const READER: Role = Role::new("reader", "Reader", &[READ]);

#[derive(Clone, Default)]
struct Heard {
    all: Arc<Mutex<Vec<(RightsChanged, Vec<Id<Account>>)>>>,
    refuses: Arc<AtomicBool>,
}

fn north() -> Uuid {
    NORTH.parse().unwrap()
}

fn papers(heard: &Heard, signer: Role) -> App {
    let heard = heard.clone();
    let module = Module::new("papers")
        .place(OFFICE)
        .role(signer)
        .role(READER)
        .hears(move |tx: Tx, it: Arc<RightsChanged>| {
            let heard = heard.clone();
            async move {
                let sign = who_holds(&tx, SIGN, OFFICE.at(north())).await?;
                check(!heard.refuses.load(Ordering::Relaxed), "not_now")?;
                heard.all.lock().unwrap().push(((*it).clone(), sign));
                Ok(())
            }
        })
        .refuses(&["not_now"]);
    App::new("papers", "0.1.0").module(module)
}

struct Office {
    app: TestApp,
    heard: Heard,
    ann: String,
    ben: String,
}

impl Office {
    async fn open() -> Self {
        let heard = Heard::default();
        let app = TestApp::start(papers(&heard, SIGNER), &[]).await;
        let (ann, ben) = (app.person("ann").await, app.person("ben").await);
        let (ann, ben) = (ann.account().await, ben.account().await);
        app.admin().await;
        heard.all.lock().unwrap().clear();
        Self {
            app,
            heard,
            ann,
            ben,
        }
    }
    fn called(&self, id: Id<Account>) -> &'static str {
        match id.to_string() {
            id if id == self.ann => "ann",
            id if id == self.ben => "ben",
            _ => "boss",
        }
    }
    fn said(&self) -> Vec<String> {
        let all = std::mem::take(&mut *self.heard.all.lock().unwrap());
        let all = all.into_iter().map(|(it, sign)| {
            let names = |ids: &[Id<Account>]| {
                let names = ids.iter().map(|id| self.called(*id));
                let names = names.filter(|name| *name != "boss");
                names.collect::<Vec<_>>().join(" ")
            };
            let because = match it.because {
                Because::StandInBegan { whom } => format!("StandInBegan for {}", self.called(whom)),
                Because::StandInEnded { whom } => format!("StandInEnded for {}", self.called(whom)),
                Because::GrantBegan
                | Because::GrantEnded
                | Because::PauseBegan
                | Because::PauseEnded
                | Because::RoleChanged => format!("{:?}", it.because),
            };
            let over = it.over.iter().map(|scope| match scope {
                Scope::Everything => "everything".to_owned(),
                Scope::Own => "own".to_owned(),
                Scope::Place { kind, id, .. } if *id == north() => format!("{kind} north"),
                Scope::Place { .. } => "elsewhere".to_owned(),
            });
            format!(
                "{because}: {}; {}; {}; may sign: {}",
                names(&it.accounts),
                it.roles.join(" "),
                over.collect::<Vec<_>>().join(" "),
                names(&sign),
            )
        });
        all.collect()
    }
    fn in_hours(&self, hours: i64) -> Timestamp {
        self.app.now() + SignedDuration::from_hours(hours)
    }
    async fn boss(&self) -> &Client {
        self.app.admin().await
    }
    fn signer(&self, whose: &str) -> Value {
        json!({"account_id": whose, "role": "signer", "scope": "place", "place_kind": "office", "place_id": NORTH})
    }
    async fn gives(&self, grant: Value) -> String {
        let made = self.boss().await.post("/api/grants", grant).await.ok();
        made["id"].as_str().unwrap().to_owned()
    }
    async fn later(&self, hours: i64) {
        self.app.later(SignedDuration::from_hours(hours));
        self.app.work().await;
    }
    async fn by_code<F, Fut>(&self, work: F) -> Result<()>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let (caller, action) = (Caller::system("test"), Action::new("papers.test"));
        self.app.context().transaction(&caller, &action, work).await
    }
}

#[tokio::test]
async fn what_somebody_may_is_told_as_it_changes() {
    let it = Office::open().await;
    let grant = it.gives(it.signer(&it.ann)).await;
    assert_eq!(
        it.said(),
        ["GrantBegan: ann; signer; office north; may sign: ann"]
    );
    let until = it.in_hours(100);
    let boss = it.boss().await;
    let stands = json!({"for_id": it.ann, "by_id": it.ben, "roles": ["signer"], "until": until});
    let stands = boss.post("/api/stand-ins", stands).await.ok();
    assert_eq!(
        it.said(),
        ["StandInBegan for ann: ben; signer; office north; may sign: ann ben"]
    );
    let pause = boss
        .post(
            "/api/pauses",
            json!({"account_id": it.ann, "grant_id": grant}),
        )
        .await
        .ok();
    assert_eq!(
        it.said(),
        ["PauseBegan: ann ben; signer; office north; may sign: "]
    );
    let pause = pause["id"].as_str().unwrap();
    boss.delete(&format!("/api/pauses/{pause}")).await.ok();
    assert_eq!(
        it.said(),
        ["PauseEnded: ann ben; signer; office north; may sign: ann ben"]
    );
    let stands = stands["id"].as_str().unwrap();
    boss.delete(&format!("/api/stand-ins/{stands}")).await.ok();
    assert_eq!(
        it.said(),
        ["StandInEnded for ann: ben; signer; office north; may sign: ann"]
    );
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert_eq!(
        it.said(),
        ["GrantEnded: ann; signer; office north; may sign: "]
    );
}

#[tokio::test]
async fn another_in_a_role_is_told_of_the_role() {
    let it = Office::open().await;
    it.gives(it.signer(&it.ann)).await;
    it.said();
    let boss = it.boss().await;
    let role = |title: &str, permissions: Value, disabled: bool| json!({"title": title, "permissions": permissions, "disabled": disabled});
    let put = async |body: Value| {
        boss.put("/api/roles/signer", body).await.ok();
        it.said()
    };
    let signs = json!(["papers.sign"]);
    assert_eq!(put(role("Who signs", signs.clone(), false)).await, [""; 0]);
    assert_eq!(
        put(role("Who signs", json!(["papers.read"]), false)).await,
        ["RoleChanged: ; signer; ; may sign: "]
    );
    assert_eq!(
        put(role("Who signs", signs.clone(), false)).await,
        ["RoleChanged: ; signer; ; may sign: ann"]
    );
    assert_eq!(
        put(role("Who signs", signs.clone(), true)).await,
        ["RoleChanged: ; signer; ; may sign: "]
    );
}

#[tokio::test]
async fn what_begins_and_ends_by_the_clock_is_told_then_and_once() {
    let it = Office::open().await;
    let mut grant = it.signer(&it.ann);
    (grant["begins_at"], grant["until"]) = (json!(it.in_hours(2)), json!(it.in_hours(6)));
    it.gives(grant).await;
    let stands = json!({"for_id": it.ann, "by_id": it.ben, "roles": ["signer"], "begins_at": it.in_hours(3), "until": it.in_hours(5)});
    let boss = it.boss().await;
    boss.post("/api/stand-ins", stands.clone())
        .await
        .refused(422, "role_not_held");
    let (ann, ben): (Id<Account>, Id<Account>) = (it.ann.parse().unwrap(), it.ben.parse().unwrap());
    let (from, till) = (it.in_hours(3), it.in_hours(5));
    let stands = move |tx: Tx| async move {
        let who = InPlaceOf { by: ben, whom: ann };
        tx.stand_in(who, &[&SIGNER], from, till).await.map(drop)
    };
    it.by_code(stands).await.unwrap();
    it.app.work().await;
    assert_eq!(it.said(), [""; 0], "nothing has begun");
    it.later(1).await;
    assert_eq!(it.said(), [""; 0]);
    it.later(1).await;
    assert_eq!(
        it.said(),
        ["GrantBegan: ann; signer; office north; may sign: ann"]
    );
    it.later(1).await;
    let began = "StandInBegan for ann: ben; signer; office north; may sign: ann ben";
    assert_eq!(it.said(), [began]);
    it.app.rounds().await;
    it.later(2).await;
    let ended = "StandInEnded for ann: ben; signer; office north; may sign: ann";
    assert_eq!(it.said(), [ended]);
    it.later(1).await;
    assert_eq!(
        it.said(),
        ["GrantEnded: ann; signer; office north; may sign: "]
    );
    it.later(48).await;
    it.app.rounds().await;
    it.app.work().await;
    assert_eq!(it.said(), [""; 0]);
    it.gives(it.signer(&it.ann)).await;
    let until = it.in_hours(2);
    it.by_code(move |tx| async move { tx.pause(ann, Some(until), "away").await.map(drop) })
        .await
        .unwrap();
    it.said();
    it.later(2).await;
    assert_eq!(it.said(), ["PauseEnded: ann; ; ; may sign: ann"]);
}

#[tokio::test]
async fn what_was_taken_back_before_is_not_told_at_its_time() {
    let it = Office::open().await;
    let boss = it.boss().await;
    let mut to_come = it.signer(&it.ann);
    to_come["begins_at"] = json!(it.in_hours(2));
    let to_come = it.gives(to_come).await;
    boss.delete(&format!("/api/grants/{to_come}")).await.ok();
    assert_eq!(it.said(), [""; 0], "it never counted");
    let mut for_a_time = it.signer(&it.ben);
    for_a_time["until"] = json!(it.in_hours(3));
    let grant = it.gives(for_a_time).await;
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert_eq!(it.said().len(), 2);
    it.later(4).await;
    assert_eq!(it.said(), [""; 0]);
    it.gives(it.signer(&it.ann)).await;
    it.app.grant(&it.ann, "reader", None).await;
    it.said();
    let ann: Id<Account> = it.ann.parse().unwrap();
    it.by_code(move |tx| async move { tx.take_all(ann).await.map(drop) })
        .await
        .unwrap();
    let said = it.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("GrantEnded: ann; reader signer; "),
        "{said:?}"
    );
}

#[tokio::test]
async fn whoever_hears_it_may_refuse_what_somebody_does_and_not_the_clock() {
    let it = Office::open().await;
    let mut grant = it.signer(&it.ann);
    grant["until"] = json!(it.in_hours(2));
    it.gives(grant).await;
    it.said();
    it.heard.refuses.store(true, Ordering::Relaxed);
    let boss = it.boss().await;
    let for_ben = boss.post("/api/grants", it.signer(&it.ben)).await;
    for_ben.refused(422, "not_now");
    let has = boss
        .get(&format!("/api/grants?account={}", it.ben))
        .await
        .ok();
    assert_eq!(has["data"], json!([]), "it was not given");
    it.later(3).await;
    let over = it.app.sql::<i64>("SELECT count(*) FROM roka_permissions.held((SELECT now + interval '3 hours' FROM (SELECT '2027-01-04T09:00:00Z'::timestamptz AS now) x)) WHERE account_id = $1::text::uuid", &[&it.ann]).await;
    assert_eq!(over, [0], "it is over all the same");
    let waits = "SELECT count(*) FROM roka_tasks.task WHERE name = 'permissions.moment' AND key LIKE '%:ends'";
    assert_eq!(
        it.app.sql::<i64>(waits, &[]).await,
        [1],
        "somebody looks after it"
    );
}

#[tokio::test]
async fn a_moment_without_a_task_gets_one() {
    let it = Office::open().await;
    let mut grant = it.signer(&it.ann);
    grant["until"] = json!(it.in_hours(30));
    it.gives(grant).await;
    it.said();
    let gone = "WITH gone AS (DELETE FROM roka_tasks.task WHERE name = 'permissions.moment' RETURNING 1) SELECT count(*) FROM gone";
    assert_eq!(it.app.sql::<i64>(gone, &[]).await, [1]);
    it.app.later(SignedDuration::from_hours(25));
    it.app.rounds().await;
    it.later(6).await;
    assert_eq!(
        it.said(),
        ["GrantEnded: ann; signer; office north; may sign: "]
    );
}

#[tokio::test]
async fn a_role_that_comes_otherwise_with_a_new_version_is_told_of() {
    let it = Office::open().await;
    it.gives(it.signer(&it.ann)).await;
    it.app.work().await;
    it.said();
    let (ann, ben) = (it.ann.clone(), it.ben.clone());
    let next = Heard::default();
    let another = Role::new("signer", "Signer", &[SIGN, READ]);
    let app = it.app.again(papers(&next, another), &[]).await;
    let it = Office {
        app,
        heard: next,
        ann,
        ben,
    };
    it.app.work().await;
    assert_eq!(it.said(), ["RoleChanged: ; signer; ; may sign: ann"]);
    let next = Heard::default();
    let app = it.app.again(papers(&next, another), &[]).await;
    let it = Office {
        app,
        heard: next,
        ann: it.ann,
        ben: it.ben,
    };
    it.app.work().await;
    assert_eq!(it.said(), [""; 0], "the same as before");
}
