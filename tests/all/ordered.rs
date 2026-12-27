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
    version: i64,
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
    stocked(&app).await;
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

/// So many of them: few different ones and many without, so that each comparison is met with the same, with more and with nothing. The
/// newest has nothing.
async fn stocked(app: &TestApp) {
    app.owner_connection()
        .await
        .batch_execute(
            "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'h');
             INSERT INTO through.goods (id, hall_id, code, state, amount, due_at, cost, version)
             SELECT CASE WHEN n < 120 THEN gen_random_uuid() ELSE 'ffffffff-ffff-4fff-bfff-ffffffffffff' END, (SELECT id FROM through.hall), n::text, (ARRAY['open', 'sold', 'gone'])[1 + n % 3], n % 2,
               CASE WHEN n % 4 > 0 THEN timestamptz '2026-01-01Z' + (n % 4) * interval '1 day' END, nullif(n % 5, 0), 1
             FROM generate_series(1, 120) AS n",
        )
        .await
        .unwrap();
}

fn ids(part: &serde_json::Value) -> Vec<uuid::Uuid> {
    let data = part["data"].as_array().unwrap().iter();
    data.map(|one| one["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

#[tokio::test]
async fn a_list_is_read_both_ways_from_a_place_in_it() {
    let listing = Listing::new()
        .filter(Goods::state)
        .sort(Goods::amount)
        .sort_by([Goods::state.up(), Goods::due_at.down()])
        .sort_by([Goods::cost.up(), Goods::due_at.up(), Goods::amount.up()]);
    let app = TestApp::start(app(listing), &[]).await;
    stocked(&app).await;
    let ann = app.person("ann").await;
    let part = async |asked: String| ann.get(&format!("/api/goods?{asked}")).await.ok();
    for (asked, order) in [
        ("", "id DESC"),
        ("sort=amount&", "amount, id"),
        ("sort=-amount&", "amount DESC, id DESC"),
        ("sort=state,-due_at&", "state, due_at DESC, id DESC"),
        ("sort=cost,due_at,amount&", "cost, due_at, amount, id"),
        (
            "sort=-cost,-due_at,-amount&",
            "cost DESC, due_at DESC, amount DESC, id DESC",
        ),
    ] {
        let sql = format!("SELECT id FROM through.goods ORDER BY {order}");
        let wanted: Vec<uuid::Uuid> = app.sql(&sql, &[]).await;
        for at in [0, 1, 40, 97, 118, 119] {
            let there = part(format!("{asked}limit=7&around={}", wanted[at])).await;
            let mut all = ids(&there);
            assert_eq!(all.len(), 7);
            assert_eq!(
                all[usize::try_from(there["at"].as_u64().unwrap()).unwrap()],
                wanted[at]
            );
            let (mut prev, mut next) = (there["prev_cursor"].clone(), there["next_cursor"].clone());
            while let Some(cursor) = prev.as_str() {
                let before = part(format!("{asked}limit=9&cursor={cursor}")).await;
                assert_eq!(before.get("next_cursor"), None);
                all.splice(0..0, ids(&before));
                assert!(all.len() <= wanted.len(), "{asked} goes round");
                prev = before["prev_cursor"].clone();
            }
            while let Some(cursor) = next.as_str() {
                let behind = part(format!("{asked}limit=9&cursor={cursor}")).await;
                assert_eq!(behind.get("prev_cursor"), None);
                all.extend(ids(&behind));
                assert!(all.len() <= wanted.len(), "{asked} goes round");
                next = behind["next_cursor"].clone();
            }
            assert_eq!(all, wanted, "{asked} from {at}");
        }
    }
    // By a value: the first that is there or behind it; of those without one, the empty come last, or first from the end on.
    for (asked, before) in [
        ("sort=amount&around=1", "amount < 1"),
        ("sort=-amount&around=0", "amount > 0"),
        ("sort=amount&around=9", "true"),
        ("sort=cost,due_at,amount&around=3", "cost < 3"),
        ("sort=cost,due_at,amount&around=5", "cost < 5"),
        (
            "sort=-cost,-due_at,-amount&around=3",
            "cost > 3 OR cost IS NULL",
        ),
        ("sort=state,-due_at&around=open", "state < 'open'"),
    ] {
        let there = part(format!("{asked}&limit=200")).await;
        let sql = format!("SELECT count(*) FROM through.goods WHERE {before}");
        let many: Vec<i64> = app.sql(&sql, &[]).await;
        assert_eq!(
            (ids(&there).len(), there["at"].as_i64()),
            (120, Some(many[0])),
            "{asked}"
        );
    }
    let sold: Vec<uuid::Uuid> = app
        .sql(
            "SELECT id FROM through.goods WHERE state = 'sold' LIMIT 1",
            &[],
        )
        .await;
    for (asked, status, code) in [
        (format!("state=open&around={}", sold[0]), 404, "not_found"),
        (format!("around={}", uuid::Uuid::new_v4()), 404, "not_found"),
        ("around=".to_owned(), 400, "query_invalid"),
        ("around=yesterday".to_owned(), 400, "query_invalid"),
        (format!("around={}&page=1", sold[0]), 400, "query_invalid"),
        (format!("around={}&count=1", sold[0]), 400, "query_invalid"),
        ("group=state".to_owned(), 400, "query_invalid"),
    ] {
        let answer = ann.get(&format!("/api/goods?{asked}")).await;
        answer.refused(status, code);
    }
}

#[tokio::test]
async fn a_list_is_put_into_groups_the_one_with_the_newest_first() {
    let listing = Listing::new()
        .filter(Goods::state)
        .filter(Goods::cost)
        .sort(Goods::amount)
        .group(Goods::state)
        .group(Goods::cost);
    let app = TestApp::start(app(listing), &[]).await;
    stocked(&app).await;
    let ann = app.person("ann").await;
    let part = async |asked: String| ann.get(&format!("/api/goods?{asked}")).await.ok();
    for (by, also, held) in [
        ("cost", "", "true"),
        ("cost", "&state=open", "state = 'open'"),
        ("state", "", "true"),
        ("state", "&cost=", "cost IS NULL"),
    ] {
        for (sort, order) in [("", "id DESC"), ("&sort=amount", "amount, id")] {
            let sql = format!(
                "SELECT max(id::text) FROM through.goods WHERE {held} GROUP BY {by} ORDER BY 1 DESC"
            );
            let newest: Vec<String> = app.sql(&sql, &[]).await;
            let (mut groups, mut next) = (Vec::new(), String::new());
            loop {
                let some = part(format!("group={by}&each=3&limit=2{also}{sort}{next}")).await;
                let its = some["groups"].as_array().unwrap().clone();
                assert!(its.len() <= 2 && groups.len() < newest.len());
                groups.extend(its);
                match some["next_cursor"].as_str() {
                    Some(cursor) => next = format!("&cursor={cursor}"),
                    None => break,
                }
            }
            assert_eq!(groups.len(), newest.len(), "{by}{also}");
            for (group, newest) in groups.iter().zip(&newest) {
                let id: uuid::Uuid = newest.parse().unwrap();
                let its = format!(
                    "WHERE {held} AND {by} IS NOT DISTINCT FROM (SELECT {by} FROM through.goods WHERE id = $1)"
                );
                let sql = format!("SELECT id FROM through.goods {its} ORDER BY {order}");
                let all: Vec<uuid::Uuid> = app.sql(&sql, &[&id]).await;
                assert_eq!(ids(group), all[..3], "{by}{also}{sort}");
                assert_eq!(
                    (group["total"].as_u64(), &group["total_is_capped"]),
                    (Some(all.len() as u64), &false.into())
                );
                assert_eq!(group["value"], group["data"][0][by]);
                // The list narrowed by it is the group.
                let value = &group["value"];
                let said = match value.as_str() {
                    Some(word) => word.to_owned(),
                    None if value.is_null() => String::new(),
                    None => value.to_string(),
                };
                assert_eq!(ids(&part(format!("{by}={said}{also}{sort}")).await), all);
            }
        }
    }
    for asked in [
        "group=amount",
        "group=",
        "each=3",
        "group=state&page=1",
        "group=state&each=21&limit=10",
    ] {
        let answer = ann.get(&format!("/api/goods?{asked}")).await;
        answer.refused(400, "query_invalid");
    }
}

#[tokio::test]
#[should_panic(expected = "through.goods (version, id) (GET /api/goods)")]
async fn groups_by_what_has_no_index_do_not_start() {
    let listing = Listing::new().filter(Goods::version).group(Goods::version);
    TestApp::start(app(listing), &[]).await;
}

#[tokio::test]
#[should_panic(expected = "through.goods (state, due_at, id) (GET /api/goods)")]
async fn an_order_no_index_gives_does_not_start() {
    let listing = Listing::new().sort_by([Goods::state.up(), Goods::due_at.up()]);
    TestApp::start(app(listing), &[]).await;
}
