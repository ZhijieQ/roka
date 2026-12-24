//! The list of what somebody can do something with now (`?can=…`): what is on it he can do, and what he can do is on it, by one rule;
//! and a page of it is as quick among very many as among few.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::collections::BTreeSet;

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

const LOOK: Permission = Permission::new("papers.look", "See all papers");
const PAY: Permission = Permission::new("papers.pay", "Pay what a paper says");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Waiting,
    Approved,
    Paid,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Paper {
    id: Id<Paper>,
    owner_id: Id<Account>,
    state: State,
    scanned: bool,
}
impl Resource for Paper {
    const NAME: &'static str = "paper";
    const TABLE: &'static str = "through.paper";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Paper::owner_id.into())
    }
    fn visible() -> Rule<Self> {
        any([may(LOOK), may(PAY), owned(), has_a_turn()])
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![approving(), paying()]
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Turn {
    id: Id<Turn>,
    paper_id: Id<Paper>,
    account_id: Id<Account>,
    over: bool,
}
impl Resource for Turn {
    const NAME: &'static str = "turn";
    const TABLE: &'static str = "through.turn";
    fn visible() -> Rule<Self> {
        nobody()
    }
}

/// It is his turn, or that of somebody whose turns he takes for now.
fn his() -> Rule<Turn> {
    let deputy = Rule::new(Vec::new(), |asked| {
        let Some(me) = asked.caller.account else {
            return "false".to_owned();
        };
        let (me, now) = (asked.params.add(me), asked.params.add(asked.now));
        format!(
            "{}account_id = ANY (ARRAY(SELECT for_id FROM through.deputy WHERE by_id = {me} AND until > {now}))",
            asked.prefix
        )
    });
    let deputy = deputy.looks_up("through.deputy", "by_id");
    Turn::account_id.is_caller().or(deputy)
}
fn has_a_turn() -> Rule<Paper> {
    named_by(Turn::paper_id, his())
}
fn approving() -> Operation<Paper> {
    Operation::new(
        "approve",
        named_by(Turn::paper_id, his().and(Turn::over.is(false))),
    )
    .when(Paper::state.is(State::Waiting), "paper_not_waiting")
    .needs(Paper::scanned.is(true), "paper_not_scanned")
}
fn paying() -> Operation<Paper> {
    Operation::new("pay", may(PAY)).when(Paper::state.is(State::Approved), "paper_not_approved")
}

async fn approve(tx: Tx, Path(id): Path<Id<Paper>>) -> Result<()> {
    let mut it = tx.lock(id, approving()).await?;
    it.state = State::Approved;
    tx.save(&mut it).await
}

fn app() -> App {
    let papers = Module::new("papers")
        .resource::<Paper>()
        .resource::<Turn>()
        .permissions(&[LOOK])
        .role(Role::new("clerk", "Clerk", &[LOOK]))
        .role(Role::new("payer", "Payer", &[PAY]))
        .routes([
            list(
                "/api/papers",
                SIGNED_IN,
                Listing::<Paper>::new().can(["approve", "pay"]),
            ),
            get(
                "/api/papers/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Paper>>| db.open(id).await.map(Json),
            ),
            post("/api/papers/{id}/approve", SIGNED_IN, approve)
                .refuses(&["paper_not_waiting", "paper_not_scanned"]),
        ]);
    App::new("papers", "0.1.0")
        .migrations(migrations!("through"))
        .module(papers)
}

async fn paper(
    app: &TestApp,
    owner: &Client,
    state: &str,
    scanned: bool,
    turns: &[(&Client, bool)],
) -> String {
    let owner = owner.account().await;
    let sql = "INSERT INTO through.paper (id, owner_id, state, scanned) VALUES (gen_random_uuid(), $1::text::uuid, $2, $3) RETURNING id::text";
    let id = app
        .sql::<String>(sql, &[&owner, &state, &scanned])
        .await
        .remove(0);
    for (who, over) in turns {
        let who = who.account().await;
        let sql = "INSERT INTO through.turn (id, paper_id, account_id, over) VALUES (gen_random_uuid(), $1::text::uuid, $2::text::uuid, $3) RETURNING id::text";
        app.sql::<String>(sql, &[&id, &who, over]).await;
    }
    id
}

fn ids(page: &Value) -> BTreeSet<String> {
    let all = page["data"].as_array().unwrap().iter();
    all.map(|one| one["id"].as_str().unwrap().to_owned())
        .collect()
}

/// What is on the list is what each of all, opened by itself, says he can do without anything first; and he can.
async fn alike(who: &Client, all: &[String], operation: &str) -> BTreeSet<String> {
    let listed = ids(&who.get(&format!("/api/papers?can={operation}")).await.ok());
    let mut opened = BTreeSet::new();
    for id in all {
        let one = who.get(&format!("/api/papers/{id}")).await;
        if one.status == 200
            && one.body["can"]
                .as_array()
                .unwrap()
                .contains(&json!({"name": operation}))
        {
            opened.insert(id.clone());
        }
    }
    assert_eq!(listed, opened);
    listed
}

#[tokio::test]
async fn what_waits_for_him_is_what_he_can_do() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
    );
    app.grant(&cid.account().await, "clerk", None).await;
    let mut all = Vec::new();
    for state in ["waiting", "approved", "paid"] {
        for scanned in [true, false] {
            for turns in [
                &[][..],
                &[(&ann, false)],
                &[(&ann, true), (&ben, false)],
                &[(&ben, true)],
            ] {
                all.push(paper(&app, &cid, state, scanned, turns).await);
            }
        }
    }
    let anns = alike(&ann, &all, "approve").await;
    assert_eq!(anns.len(), 1);
    assert_eq!(alike(&ben, &all, "approve").await.len(), 1);
    // He sees them all, and none waits for him.
    assert_eq!(ids(&cid.get("/api/papers").await.ok()).len(), 24);
    assert!(alike(&cid, &all, "approve").await.is_empty());
    // Whoever takes her turns has hers beside his own, as long as he does.
    let takes = "INSERT INTO through.deputy (for_id, by_id, until) VALUES ($1::text::uuid, $2::text::uuid, $3) RETURNING 1";
    let until = app.context().now() + SignedDuration::from_hours(1);
    app.sql::<i32>(takes, &[&ann.account().await, &ben.account().await, &until])
        .await;
    assert_eq!(alike(&ben, &all, "approve").await.len(), 2);
    let one = anns.first().unwrap();
    ben.post(&format!("/api/papers/{one}/approve"), json!({}))
        .await
        .ok();
    assert!(alike(&ann, &all, "approve").await.is_empty());
    // A role given lets him the next moment, and one taken away no more.
    let bens = ben.account().await;
    app.grant(&bens, "payer", None).await;
    assert_eq!(alike(&ben, &all, "pay").await.len(), 9);
    let either = ids(&ben.get("/api/papers?can=approve,pay").await.ok());
    assert_eq!(either.len(), 10);
    let boss = app.admin().await;
    let held = boss.get(&format!("/api/grants?account={bens}")).await.ok();
    let grant = held["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert!(alike(&ben, &all, "pay").await.is_empty());
    // Her turns are his no more once the time is over.
    paper(&app, &cid, "waiting", true, &[(&ann, false)]).await;
    let more = ids(&ben.get("/api/papers?can=approve").await.ok()).len();
    assert_eq!(more, 2);
    app.later(SignedDuration::from_hours(2));
    assert_eq!(alike(&ben, &all, "approve").await.len(), 1);
    ben.get("/api/papers?can=burn")
        .await
        .refused(400, "query_invalid");
}

#[tokio::test]
#[should_panic(
    expected = "one of through.paper.scanned (GET /api/orphans, for what can be done by change)"
)]
async fn without_any_index_to_find_them_by_it_does_not_start() {
    #[derive(Clone, Debug, Serialize, Schema, Record)]
    struct Orphan {
        id: Id<Orphan>,
        scanned: bool,
    }
    impl Resource for Orphan {
        const NAME: &'static str = "orphan";
        const TABLE: &'static str = "through.paper";
        fn visible() -> Rule<Self> {
            anyone()
        }
        fn operations() -> Vec<Operation<Self>> {
            vec![Operation::new("change", Orphan::scanned.is(true))]
        }
    }
    let orphans = Module::new("orphans").resource::<Orphan>().routes([list(
        "/api/orphans",
        SIGNED_IN,
        Listing::<Orphan>::new().can(["change"]),
    )]);
    let app = App::new("orphans", "0.1.0")
        .migrations(migrations!("through"))
        .module(orphans);
    TestApp::start(app, &[]).await;
}

/// By hand, alone on the machine: `cargo nextest run --release -p roka-tests --run-ignored only --no-capture -E "test(waiting::)"`.
#[tokio::test]
#[ignore = "a measurement, run by hand"]
#[allow(clippy::print_stdout, reason = "a measurement says what it measured")]
async fn a_page_among_a_hundred_thousand() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
    );
    app.grant(&cid.account().await, "clerk", None).await;
    let fill = format!(
        "INSERT INTO through.paper SELECT gen_random_uuid(), CASE WHEN n % 1000 = 0 THEN '{ann}'::uuid ELSE gen_random_uuid() END, CASE WHEN n % 50 = 0 THEN 'waiting' ELSE 'paid' END, true FROM generate_series(1, 100000) n;
         INSERT INTO through.turn SELECT gen_random_uuid(), id, CASE WHEN k = 1 AND random() < 0.01 THEN '{ann}'::uuid WHEN k = 2 AND random() < 0.01 THEN '{cid}'::uuid ELSE gen_random_uuid() END, state = 'paid' FROM through.paper, generate_series(1, 3) k;
         INSERT INTO through.deputy SELECT '{ann}'::uuid, '{ben}'::uuid, '2100-01-01';
         ANALYZE through.paper, through.turn, through.deputy;",
        ann = ann.account().await,
        ben = ben.account().await,
        cid = cid.account().await,
    );
    app.owner_connection()
        .await
        .batch_execute(&fill)
        .await
        .unwrap();
    for (name, who) in [
        ("ann", &ann),
        ("ben, for ann", &ben),
        ("cid, who sees all", &cid),
    ] {
        for at in [
            "/api/papers?can=approve",
            "/api/papers?can=approve,pay",
            "/api/papers?can=approve&limit=50",
            "/api/papers",
        ] {
            let mut took = Vec::new();
            let mut there = 0;
            for _ in 0..20 {
                let begun = std::time::Instant::now();
                there = who.get(at).await.ok()["data"].as_array().unwrap().len();
                took.push(begun.elapsed());
            }
            took.sort();
            println!(
                "{name} {at}: {there} there, p50 {:?}, p90 {:?}, max {:?}",
                took[10], took[17], took[19]
            );
        }
    }
}
