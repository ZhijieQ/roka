//! How long two lists take that no index answers whole: what is another's to do where nobody is there who would do it, and one in the
//! order of a field he sees of some records only. Run by hand, built for release, alone on the machine:
//! `cargo nextest run --release -p roka-tests --run-ignored only --no-capture -E "test(many::)"`.
#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    reason = "a measurement says what it measured"
)]

use std::time::Instant;

use roka::prelude::*;
use roka_testing::{Client, TestApp};

const HALL: Place = Place::new("hall");
const PASS: Permission = Permission::new("wishes.pass", "Pass a wish").in_places(&[HALL]);
const PASS_INSTEAD: Permission = Permission::new(
    "wishes.pass_instead",
    "Pass one where nobody is whose it is",
);
const KEEP: Permission =
    Permission::new("goods.keep", "Keep the goods of a hall").in_places(&[HALL]);
const BUY: Permission = Permission::new("goods.buy", "Buy goods").in_places(&[HALL]);
const HEAD: Role = Role::new("head", "Runs a hall", &[PASS]);
const DEPUTY: Role = Role::new("deputy", "Takes the place of a head", &[PASS_INSTEAD]);
const KEEPER: Role = Role::new("keeper", "Keeper", &[KEEP]);
const BUYER: Role = Role::new("buyer", "Buyer", &[BUY]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Wish {
    id: Id<Wish>,
    hall_id: Id<Wish>,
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
        may(PASS).or(may_anywhere(PASS_INSTEAD))
    }
    fn operations() -> Vec<Operation<Self>> {
        let nobody_else = nobody_holds(PASS, [Wish::made_by.into()]);
        let his = may(PASS).and(not(Wish::made_by.is_caller()));
        vec![Operation::new(
            "pass",
            his.or(may(PASS_INSTEAD).and(nobody_else)),
        )]
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Goods {
    id: Id<Goods>,
    hall_id: Id<Wish>,
    code: String,
    state: String,
    amount: i32,
    cost: Option<i32>,
    version: i64,
}
impl Resource for Goods {
    const NAME: &'static str = "goods";
    const TABLE: &'static str = "through.goods";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HALL.in_column(Goods::hall_id)]
    }
    fn visible() -> Rule<Self> {
        may(KEEP)
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Goods::cost, may(BUY))]
    }
}

fn system() -> App {
    let module = Module::new("many")
        .resource::<Wish>()
        .resource::<Goods>()
        .nested_place(HALL, "SELECT id, within_id FROM through.hall")
        .role(HEAD)
        .role(DEPUTY)
        .role(KEEPER)
        .role(BUYER)
        .routes([
            list(
                "/api/wishes",
                SIGNED_IN,
                Listing::<Wish>::new().can(["pass"]),
            ),
            list("/api/wishes/plain", SIGNED_IN, Listing::<Wish>::new()).named("list_plainly"),
            list(
                "/api/goods",
                KEEP,
                Listing::<Goods>::new()
                    .sort(Goods::amount)
                    .sort(Goods::cost),
            ),
        ]);
    App::new("many", "0.1.0")
        .migrations(migrations!("through"))
        .module(module)
}

/// The same asked forty times; the first five, for which nothing is warm, are left out.
async fn say(what: &str, who: &Client, path: &str) {
    let mut took = Vec::new();
    for _ in 0..45 {
        let at = Instant::now();
        let page = who.get(path).await.ok();
        took.push(at.elapsed().as_secs_f64() * 1000.0);
        assert!(!page["data"].as_array().unwrap().is_empty(), "{what}");
    }
    let mut took = took.split_off(5);
    took.sort_by(f64::total_cmp);
    println!("{what}: ms p50 {:.1} p95 {:.1}", took[20], took[37]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, run by hand"]
async fn lists_that_no_index_answers_whole() {
    let app = TestApp::start(system(), &[("APP_RATE", "100000"), ("APP_BURST", "100000")]).await;
    let halls: Vec<String> = app
        .sql("INSERT INTO through.hall SELECT gen_random_uuid(), NULL, 'hall ' || n FROM generate_series(1, 200) n RETURNING id::text", &[])
        .await;
    let (dan, kim, all) = (
        app.person("dan").await,
        app.person("kim").await,
        app.person("all").await,
    );
    app.grant(&dan.account().await, "deputy", None).await;
    for (who, everywhere) in [(&kim, false), (&all, true)] {
        let who = who.account().await;
        app.grant(&who, "keeper", None).await;
        if everywhere {
            app.grant(&who, "buyer", None).await;
        } else {
            for hall in &halls[..100] {
                app.grant(&who, "buyer", Some(("hall", hall))).await;
            }
        }
    }
    // In fifty of the halls nobody is.
    for (n, hall) in halls[..150].iter().enumerate() {
        let head = app.person(&format!("head{n}")).await.account().await;
        app.grant(&head, "head", Some(("hall", hall))).await;
    }
    for sql in [
        "WITH h AS (SELECT id, row_number() OVER () AS n FROM through.hall), a AS (SELECT id, row_number() OVER () AS n, count(*) OVER () AS many FROM roka_accounts.account) INSERT INTO through.wish (id, hall_id, made_by) SELECT gen_random_uuid(), h.id, a.id FROM generate_series(1, 20000) g JOIN h ON h.n = g % 200 + 1 JOIN a ON a.n = g % a.many + 1 RETURNING 1",
        "WITH h AS (SELECT id, row_number() OVER () AS n FROM through.hall) INSERT INTO through.goods (id, hall_id, code, state, amount, cost, version) SELECT gen_random_uuid(), h.id, 'g' || g, 'open', g % 997, (g * 7919) % 100003, 1 FROM generate_series(1, 50000) g JOIN h ON h.n = g % 200 + 1 RETURNING 1",
    ] {
        app.sql::<i32>(sql, &[]).await;
    }
    app.sql::<i32>("ANALYZE", &[]).await;
    println!("20,000 wishes, 50,000 goods, 200 halls, 150 heads; a page of 50");
    say("wishes, plainly", &dan, "/api/wishes/plain?page_size=50").await;
    say(
        "wishes, each with whether he may pass it where nobody else is",
        &dan,
        "/api/wishes?page_size=50",
    )
    .await;
    say(
        "only those he may pass",
        &dan,
        "/api/wishes?can=pass&page_size=50",
    )
    .await;
    for (who, sees) in [(&all, "all"), (&kim, "half")] {
        say(
            &format!("goods by amount, who sees {sees} of the costs"),
            who,
            "/api/goods?sort=amount&page_size=50",
        )
        .await;
        say(
            &format!("goods by cost, who sees {sees} of the costs"),
            who,
            "/api/goods?sort=cost&page_size=50",
        )
        .await;
    }
}
