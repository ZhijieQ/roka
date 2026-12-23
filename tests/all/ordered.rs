//! A list in the order of several fields, each its own way, read on and on.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::TestApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Open,
    Sold,
    Gone,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Goods {
    id: Id<Goods>,
    state: State,
    due_at: Option<Timestamp>,
    cost: Option<i32>,
    amount: i32,
}

impl Resource for Goods {
    const NAME: &'static str = "goods";
    const TABLE: &'static str = "through.goods";
    // The same rows, without all that is to be said of a new one.
    const SHOWN_ONLY: bool = true;
    fn visible() -> Rule<Self> {
        anyone()
    }
}

fn app(listing: Listing<Goods>) -> App {
    App::new("ordered", "0.1.0")
        .migrations(migrations!("through"))
        .module(Module::new("goods").resource::<Goods>().routes([list(
            "/api/goods",
            SIGNED_IN,
            listing,
        )]))
}

#[tokio::test]
async fn a_list_goes_by_several_fields_each_its_own_way_and_loses_none() {
    let listing = Listing::new()
        .sort(Goods::amount)
        .sort_by([Goods::state.up(), Goods::due_at.down()])
        .sort_by([Goods::cost.up(), Goods::due_at.up(), Goods::amount.up()]);
    let app = TestApp::start(app(listing), &[]).await;
    // Few different ones and many without, so that each comparison is met with the same, with more and with nothing.
    app.owner_connection()
        .await
        .batch_execute(
            "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'h');
             INSERT INTO through.goods (id, hall_id, code, state, amount, due_at, cost, version)
             SELECT gen_random_uuid(), (SELECT id FROM through.hall), n::text, (ARRAY['open', 'sold', 'gone'])[1 + n % 3], n % 2,
               CASE WHEN n % 4 > 0 THEN timestamptz '2026-01-01Z' + (n % 4) * interval '1 day' END, nullif(n % 5, 0), 1
             FROM generate_series(1, 120) AS n",
        )
        .await
        .unwrap();
    let ann = app.person("ann").await;
    for (asked, order) in [
        ("amount", "amount, id"),
        ("-amount", "amount DESC, id DESC"),
        ("state,-due_at", "state, due_at DESC, id DESC"),
        ("-state,due_at", "state DESC, due_at, id"),
        ("cost,due_at,amount", "cost, due_at, amount, id"),
        (
            "-cost,-due_at,-amount",
            "cost DESC, due_at DESC, amount DESC, id DESC",
        ),
    ] {
        let wanted: Vec<uuid::Uuid> = app
            .sql(
                &format!("SELECT id FROM through.goods ORDER BY {order}"),
                &[],
            )
            .await;
        let (mut all, mut next) = (Vec::new(), String::new());
        loop {
            let part = ann
                .get(&format!("/api/goods?sort={asked}&limit=7{next}"))
                .await
                .ok();
            let ids = part["data"].as_array().unwrap().iter();
            all.extend(ids.map(|one| one["id"].as_str().unwrap().parse::<uuid::Uuid>().unwrap()));
            assert!(all.len() <= wanted.len(), "{asked} goes round");
            match part["next_cursor"].as_str() {
                Some(cursor) => next = format!("&cursor={cursor}"),
                None => break,
            }
        }
        assert_eq!(all, wanted, "{asked}");
    }
    for other in [
        "state",
        "state,due_at",
        "-due_at,state",
        "state,-due_at,id",
        "",
    ] {
        ann.get(&format!("/api/goods?sort={other}"))
            .await
            .refused(400, "query_invalid");
    }
}

#[tokio::test]
#[should_panic(expected = "through.goods (state, due_at, id) (GET /api/goods)")]
async fn an_order_no_index_gives_does_not_start() {
    let listing = Listing::new().sort_by([Goods::state.up(), Goods::due_at.up()]);
    TestApp::start(app(listing), &[]).await;
}
