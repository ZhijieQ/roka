//! What is older still is pressed into blocks: it is found, seen and listed as ever, and comes out as it went in.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::collections::BTreeSet;

use roka::{
    core::{
        Reshapes,
        packs::{
            PacksWent, follow_packs, mend_pack, packs_carried, packs_in_copies, packs_kept,
            whole_pack,
        },
    },
    files::{Place, moving},
    prelude::Module,
};
use roka_database::{File, Set, migrate_watched};
use roka_testing::{Client, Value, json};

use crate::warm::{DAY, Shop, bob, ids};

/// All there is of the orders that is not pressed.
const ALL: &str = "SELECT coalesce(string_agg(t.x, ',' ORDER BY t.x), '') FROM (SELECT o::text AS x FROM shop.orders o UNION ALL SELECT l::text FROM shop.order_lines l) t";
const BLOCKS: &str = "SELECT count(*) FROM roka_cold.block WHERE kind = 'order'";
const ORDERS: &str = "SELECT count(*) FROM shop.orders";
const LINES: &str = "SELECT count(*) FROM shop.order_lines";
const EVER: &str = "placed_at=2000-01-01T00:00:00Z..";

/// Where the orders themselves are pressed too, and not only their lines.
fn whole() -> roka::App {
    let pressed = Module::new("whole").may_be_pressed("shop.orders", "nobody counts them here");
    shop::app().module(pressed)
}

pub(crate) async fn presses(shop: &Shop) {
    shop.on().await;
    shop.sets("orders.cold_after_days", json!(60)).await;
    shop.sets("cold.on", json!(true)).await;
    shop.app.program.run_round("roka.warm").await.unwrap();
    shop.app.program.run_round("roka.cold").await.unwrap();
}
async fn text(shop: &Shop) -> String {
    shop.app.sql::<String>(ALL, &[]).await.remove(0)
}

async fn seen(who: &Client, id: &str) -> Value {
    let order = who.get(&format!("/api/orders/{id}")).await.ok();
    let listed = who.get(&format!("/api/orders?id={id}")).await.ok();
    json!({"order": order, "listed": listed})
}

async fn one_is_pressed(app: roka::App, head: bool) {
    let shop = Shop::open_as(app, &[]).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let old = shop.ordered(&who, true).await;
    app.later(DAY * 200);
    let who = bob(app).await;
    let open = shop.ordered(&who, false).await;
    let was = text(&shop).await;
    shop.on().await;
    app.program.run_round("roka.warm").await.unwrap();
    let before = seen(&who, &old).await;
    presses(&shop).await;
    assert_eq!(shop.n(BLOCKS).await, 1);
    assert_eq!(shop.n(LINES).await, 1);
    assert_eq!(shop.n(ORDERS).await, if head { 1 } else { 2 });
    assert_eq!(seen(&who, &old).await, before);

    let path = format!("/api/orders/{old}");
    who.post(&format!("{path}/cancel"), json!({}))
        .await
        .refused(422, "record_is_old");
    let to = json!({"address": "2 Low Street"});
    who.put(&format!("{path}/address"), to)
        .await
        .refused(422, "record_is_old");
    let other = app.sign_up("eve@example.com").await;
    other.get(&path).await.refused(404, "not_found");
    assert_eq!(all_of(&other, EVER).await, Vec::<String>::new());

    let list = who.get("/api/orders").await.ok();
    assert_eq!(ids(&list), [open.as_str()]);
    assert_eq!(list["old"]["listed"], json!(false));
    for more in ["", "&sort=placed_at", "&limit=1", "&page=1"] {
        let mut found = all_of(&who, &format!("{EVER}{more}")).await;
        found.sort();
        let mut both = vec![old.clone(), open.clone()];
        both.sort();
        assert_eq!(found, both, "{more}");
    }
    let list = all_of(&who, &format!("{EVER}&status=cancelled")).await;
    assert_eq!(list, [old.as_str()]);
    let day = app.now().strftime("placed_at=%Y-%m-%dT00:00:00Z..");
    assert_eq!(all_of(&who, &day.to_string()).await, [open.as_str()]);
    let file = who.copied().with_header("accept", "text/csv");
    let (_, file) = file.bytes(&format!("/api/orders?{EVER}&columns=id")).await;
    assert_eq!(String::from_utf8(file).unwrap().lines().count(), 3);

    let about = json!({"kind": "order", "id": old});
    let admin = app.admin().await;
    admin.post("/api/old/bring-back", about).await.ok();
    assert_eq!(text(&shop).await, was);
    assert_eq!(shop.n(BLOCKS).await, 0);
}

#[tokio::test]
async fn an_order_is_pressed_and_seen_as_before() {
    one_is_pressed(whole(), true).await;
}

#[tokio::test]
async fn its_lines_alone_are_pressed_and_seen_as_before() {
    one_is_pressed(shop::app(), false).await;
}

/// Read on and on, as a page does: by the cursor of the list, or by that of what is old behind its pages.
async fn all_of(who: &Client, asked: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut next = asked.to_owned();
    loop {
        let page = who.get(&format!("/api/orders?{next}")).await.ok();
        all.extend(ids(&page).into_iter().map(str::to_owned));
        let on = page["next_cursor"]
            .as_str()
            .or(page["old"]["next_cursor"].as_str());
        let Some(on) = on else { return all };
        next = format!("{}&cursor={on}", asked.replace("&page=1", ""));
    }
}

#[tokio::test]
async fn many_are_listed_through_every_block_and_come_out_whole() {
    let shop = Shop::open_as(whole(), &[]).await;
    let app = &shop.app;
    shop.many(1300, 200).await;
    shop.many(30, 40).await;
    let who = app
        .anyone()
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    shop.ordered(&who, false).await;
    let was = text(&shop).await;
    let sorted = "SELECT id::text FROM shop.orders ORDER BY placed_at DESC, id DESC";
    let sorted = app.sql::<String>(sorted, &[]).await;
    presses(&shop).await;
    assert_eq!(shop.n(BLOCKS).await, 3);
    assert_eq!(shop.n(ORDERS).await, 31);

    // Those near in date lie together: what is pressed comes in the order that was asked for, too.
    let by_date = all_of(&who, &format!("{EVER}&sort=-placed_at&limit=200")).await;
    assert_eq!(by_date.iter().collect::<BTreeSet<_>>().len(), 1331);
    assert_eq!(by_date, sorted);

    // By pages those that are not pressed are counted, and behind the last page the others come.
    let page = format!("/api/orders?{EVER}&page=1&page_size=20");
    let page = who.get(&page).await.ok();
    assert_eq!(page["total"], json!(31), "{}", page["old"]);
    assert!(page["old"]["reached"].is_string());
    let on = page["old"]["next_cursor"].as_str().unwrap();
    let behind = format!("/api/orders?{EVER}&limit=200&cursor={on}");
    let behind = who.get(&behind).await.ok();
    assert_eq!(ids(&behind).len(), 200);

    let admin = app.admin().await;
    admin
        .post("/api/old/unpack-all", json!({}))
        .await
        .refused(422, "old_is_on");
    let stands = admin.get("/api/old").await.ok();
    let mut kinds = stands["kinds"].as_array().unwrap().iter();
    let order = kinds.find(|one| one["kind"] == json!("order")).unwrap();
    assert_eq!(order["cold"]["n"], json!(1300), "{order}");
    shop.sets("cold.on", json!(false)).await;
    admin.post("/api/old/unpack-all", json!({})).await.ok();
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n(BLOCKS).await, 0);
    assert_eq!(text(&shop).await, was);
}

/// What was done lies in blocks by what it was done to, and is still told in the order of time.
/// From a place in it both ways to the ends.
async fn both_ways(who: &Client, asked: &str, around: &str) -> (Vec<String>, String) {
    let list = async |more: String| {
        let page = who.get(&format!("/api/orders?{asked}{more}")).await.ok();
        assert_ne!(page["old"]["listed"], json!(false), "{asked}{more}");
        let its: Vec<String> = ids(&page).into_iter().map(str::to_owned).collect();
        let on = |way: &str| page[way].as_str().map(str::to_owned);
        (
            its,
            on("prev_cursor"),
            on("next_cursor"),
            page["at"].as_u64(),
        )
    };
    let (mut all, mut prev, mut next, at) = list(format!("&limit=200&around={around}")).await;
    let at = all
        .get(usize::try_from(at.unwrap()).unwrap())
        .cloned()
        .unwrap_or_default();
    while let Some(on) = prev {
        let (its, on, none, _) = list(format!("&limit=200&cursor={on}")).await;
        assert_eq!(none, None);
        all.splice(0..0, its);
        prev = on;
    }
    while let Some(on) = next {
        let (its, none, on, _) = list(format!("&limit=200&cursor={on}")).await;
        assert_eq!(none, None);
        all.extend(its);
        next = on;
    }
    (all, at)
}

async fn a_place_is_found(app: roka::App) {
    let shop = Shop::open_as(app, &[]).await;
    let app = &shop.app;
    shop.many(5200, 200).await;
    shop.many(60, 40).await;
    let who = app
        .anyone()
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    let open = shop.ordered(&who, false).await;
    let mut sorted = Vec::new();
    for order in ["placed_at DESC, id DESC", "placed_at, id", "id DESC"] {
        let sql = format!("SELECT id::text FROM shop.orders ORDER BY {order}");
        sorted.push(app.sql::<String>(&sql, &[]).await);
    }
    presses(&shop).await;
    assert!(shop.n(BLOCKS).await > 8);
    for (asked, wanted) in ["sort=-placed_at", "sort=placed_at", ""]
        .iter()
        .zip(&sorted)
    {
        for nth in [3, 2600] {
            if wanted[nth] == open {
                continue;
            }
            let (all, at) = both_ways(&who, asked, &wanted[nth]).await;
            assert_eq!(at, wanted[nth], "{asked} from {nth}");
            assert_eq!(&all, wanted, "{asked} from {nth}");
        }
    }
    // By a day, of which nothing has to be known: what is there first is what the order has there.
    let day = (app.now() - DAY * 202)
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let (all, _) = both_ways(&who, "sort=-placed_at", &day).await;
    assert_eq!(all, sorted[0]);
    let first = app.now() - DAY * 202;
    let there = format!("/api/orders?placed_at=..{first}&sort=-placed_at&limit=1");
    let there = who.get(&there).await.ok();
    let (_, at) = both_ways(&who, "sort=-placed_at", &first.to_string()).await;
    assert_eq!(at, ids(&there)[0]);
    // Where there is little of what he asks for it stops now and then, and comes to the end all the same.
    let (all, _) = both_ways(&who, "status=placed&sort=-placed_at", &day).await;
    assert_eq!(all, [open.as_str()]);
    // From one that is not old he is given what is not; the time that he asks for says it otherwise.
    let around = format!("/api/orders?sort=-placed_at&around={open}");
    let hot = who.get(&around).await.ok();
    assert_eq!(
        (ids(&hot), &hot["old"]["listed"]),
        (vec![open.as_str()], &json!(false))
    );
    let (all, at) = both_ways(&who, &format!("{EVER}&sort=-placed_at"), &open).await;
    assert_eq!((&all, at), (&sorted[0], open));
}

#[tokio::test]
async fn a_list_is_read_both_ways_from_a_place_among_what_is_pressed() {
    a_place_is_found(whole()).await;
}

#[tokio::test]
async fn a_list_is_read_both_ways_from_a_place_whose_lines_are_pressed() {
    a_place_is_found(shop::app()).await;
}

#[tokio::test]
async fn what_was_done_is_told_out_of_blocks_too() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let account = who.account().await;
    let order = shop.ordered(&who, true).await;
    let lines: Vec<uuid::Uuid> = (0..700).map(|_| roka_values::made(app.now())).collect();
    app.sql::<i32>(
        "INSERT INTO roka.audit (id, at, account_id, action, outcome, codes, way, cause, agent) SELECT id, $1, $2::text::uuid, 'test.old', 'done', '{}', 'system', 'test', '' FROM unnest($3::uuid[]) id RETURNING 1",
        &[&app.now(), &account, &lines],
    )
    .await;
    app.sql::<i32>(
        "INSERT INTO roka_notices.notice (id, account_id, kind, said, at, shown, read_at) SELECT gen_random_uuid(), $1::text::uuid, 'x', '{\"plain\": \"x\"}'::jsonb, $2::timestamptz, true, $2::timestamptz FROM generate_series(1, 120) n RETURNING 1",
        &[&account, &app.now()],
    )
    .await;
    app.later(DAY * 400);
    let admin = app.admin().await;
    let history = format!("/api/history?kind=order&record_id={order}");
    let audit = format!("/api/audit?account={account}");
    let notices = "SELECT id::text FROM roka_notices.notice WHERE account_id = $1::text::uuid AND shown ORDER BY id DESC";
    let was_told = app.sql::<String>(notices, &[&account]).await;
    let was_history = admin.get(&history).await.ok();
    let was_done = scrolled(admin, &audit).await;
    assert!(was_done.len() >= 700);

    shop.on().await;
    for kind in ["audit", "notices"] {
        shop.sets(&format!("{kind}.warm_after_days"), json!(100))
            .await;
        shop.sets(&format!("{kind}.cold_after_days"), json!(200))
            .await;
    }
    shop.sets("cold.on", json!(true)).await;
    app.program.run_round("roka.warm").await.unwrap();
    app.program.run_round("roka.cold").await.unwrap();
    let left = "SELECT count(*) FROM roka.audit WHERE action = 'test.old'";
    assert_eq!(shop.n(left).await, 0);
    assert_eq!(admin.get(&history).await.ok(), was_history);
    // What he did meanwhile stands before it.
    let all = scrolled(admin, &audit).await;
    assert!(all.ends_with(&was_done));
    // From one that is pressed, up to the first that is not and beyond.
    let from = all.len() - 300;
    let newer = above(admin, &audit, &all[from]).await;
    assert_eq!(newer, all[..from]);
    let who = bob(app).await;
    let told = scrolled(&who, "/api/me/notices?").await;
    let newer = above(&who, "/api/me/notices?limit=30", &told[100]).await;
    assert_eq!(newer, told[..100]);
    let told: Vec<&str> = told.iter().map(|one| one["id"].as_str().unwrap()).collect();
    assert!(told.len() >= 120);
    assert_eq!(told, was_told);
}

/// However many blocks lie before what somebody looks for, all of it is found, in its order: more of them than are asked for at once.
#[tokio::test]
async fn what_was_done_is_found_behind_very_many_blocks() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let account = who.account().await;
    shop.ordered(&who, true).await;
    app.later(DAY * 400);
    let admin = app.admin().await;
    let audit = format!("/api/audit?account={account}");
    let was = scrolled(admin, &audit).await;
    let all = scrolled(admin, "/api/audit?").await;
    shop.on().await;
    shop.sets("audit.warm_after_days", json!(100)).await;
    shop.sets("audit.cold_after_days", json!(200)).await;
    shop.sets("cold.on", json!(true)).await;
    app.program.run_round("roka.warm").await.unwrap();
    app.program.run_round("roka.cold").await.unwrap();
    // Newer ones that name nobody and of which nothing counts any more, many of them at the same place.
    let ids: Vec<&str> = all.iter().map(|one| one["id"].as_str().unwrap()).collect();
    let db = app.owner_connection().await;
    db.batch_execute("SET roka.old = 'moves'").await.unwrap();
    let sql = "WITH b AS (INSERT INTO roka_cold.block (kind, batch, records, rows, low, high, first, last, dates, names, shapes, size, sum, body, at)
          SELECT kind, batch, records, rows, low, ('ffffffff-ffff-7fff-bfff-' || lpad(to_hex(n / 300), 12, '0'))::uuid, first, last, dates, decode(repeat('00', length(names)), 'hex'), shapes, size, sum, body, at
          FROM (SELECT * FROM roka_cold.block WHERE kind = 'audit' ORDER BY id LIMIT 1) one, generate_series(1, 1200) n RETURNING id)
        INSERT INTO roka_cold.void (block, id) SELECT b.id, w.id::uuid FROM b, unnest($1::text[]) AS w (id)";
    db.execute(sql, &[&ids]).await.unwrap();
    let now = scrolled(admin, &audit).await;
    assert!(now.ends_with(&was));
    let (last, before) = now.split_last().unwrap();
    assert_eq!(above(admin, &audit, last).await, before);
    // Where nobody is sought each has to be opened.
    db.batch_execute(
        "DELETE FROM roka_cold.block WHERE high >= 'ffffffff-ffff-7fff-bfff-000000000001'",
    )
    .await
    .unwrap();
    assert!(scrolled(admin, "/api/audit?").await.ends_with(&all));
}

/// Who goes on from where he was long ago is told all that changed since, once; and what was sent to others is there to be looked at.
#[tokio::test]
async fn whoever_goes_on_from_long_ago_misses_nothing() {
    let shop = Shop::open_as(whole(), &[]).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let from = who.get("/api/changes?kinds=order").await.ok();
    let from = from["after"].as_str().unwrap();
    let mut made = Vec::new();
    for n in 0..12 {
        made.push(shop.ordered(&who, n % 4 != 0).await);
        app.later(DAY * 5);
    }
    let admin = app.admin().await;
    let hook = json!({"url": "https://example.com/hears", "kinds": ["order"], "account_id": admin.account().await});
    let hook = admin.post("/api/hooks", hook).await.ok();
    let hook = hook["hook"]["id"].as_str().unwrap().to_owned();
    app.sql::<i32>(
        "INSERT INTO roka_hooks.delivery (id, hook_id, change_id, kind, record_id, op, at, state, next_at) SELECT gen_random_uuid(), $1::text::uuid, gen_random_uuid(), 'order', gen_random_uuid(), 'update', $2, 'sent', $2 FROM generate_series(1, 90) RETURNING 1",
        &[&hook, &app.now()],
    )
    .await;
    app.later(DAY * 300);
    let who = bob(app).await;
    let admin = app.admin().await;
    let was = told_since(&who, from).await;
    let sent_was = sent(admin, &hook).await;
    assert_eq!(sent_was.len(), 90);
    let each: BTreeSet<&str> = was.iter().map(String::as_str).collect();
    assert_eq!(each, made.iter().map(String::as_str).collect());

    for kind in ["audit", "hooks"] {
        shop.sets(&format!("{kind}.warm_after_days"), json!(100))
            .await;
        shop.sets(&format!("{kind}.cold_after_days"), json!(200))
            .await;
    }
    presses(&shop).await;
    let left = "SELECT count(*) FROM roka.audit WHERE kind = 'order' AND op IS NOT NULL";
    assert_eq!(shop.n(left).await, 0);
    assert_eq!(shop.n("SELECT count(*) FROM roka_hooks.delivery").await, 0);
    assert_eq!(told_since(&who, from).await, was);
    assert_eq!(sent(admin, &hook).await, sent_was);
}

async fn told_since(who: &Client, from: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut after = from.to_owned();
    loop {
        let path = format!("/api/changes?kinds=order&after={after}");
        let page = who.get(&path).await.ok();
        let its = page["data"].as_array().unwrap().iter();
        all.extend(its.map(|one| one["id"].as_str().unwrap().to_owned()));
        let next = page["after"].as_str().unwrap();
        if next == after || page["data"].as_array().unwrap().is_empty() && page["more"] != true {
            return all;
        }
        after = next.to_owned();
    }
}

async fn sent(who: &Client, hook: &str) -> Vec<String> {
    let all = scrolled(who, &format!("/api/hooks/{hook}/deliveries?limit=2")).await;
    let ids = all.iter().map(|one| one["id"].as_str().unwrap().to_owned());
    ids.collect()
}

/// Whoever closes his account is out of what is pressed at once for whoever looks, and out of the blocks themselves after the next round.
async fn one_leaves(app: roka::App) {
    let shop = Shop::open_as(app, &[]).await;
    let app = &shop.app;
    let (who, other) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("eve@example.com").await,
    );
    let account = who.account().await;
    let (his, hers) = (
        shop.ordered(&who, true).await,
        shop.ordered(&other, true).await,
    );
    app.later(DAY * 200);
    shop.sets("audit.warm_after_days", json!(100)).await;
    shop.sets("audit.cold_after_days", json!(150)).await;
    presses(&shop).await;
    let ever = |id: &str| format!("/api/orders/{id}");
    let staff = async || {
        app.anyone()
            .signed_in("manager@example.com", roka_testing::PASSWORD)
            .await
    };
    let was = staff().await.get(&ever(&hers)).await.ok();
    assert_eq!(was["order"]["address"], json!("1 High Street"), "{was}");
    // What it goes by later is not what somebody undid before.
    staff().await.get(&ever(&his)).await.ok();

    bob(app).await.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    let gone = staff().await.get(&ever(&his)).await.ok();
    assert_eq!(gone["order"]["address"], json!(""), "{gone}");
    assert_eq!(staff().await.get(&ever(&hers)).await.ok(), was);
    let admin = app.admin().await;
    let seen = admin.get("/api/old").await.ok();
    assert_eq!(seen["leaving"]["people"], json!(1), "{seen}");
    let done = format!("/api/audit?account={account}");
    let whence = |lines: Vec<Value>| lines.iter().any(|one| one["address"].is_string());
    assert!(!whence(scrolled(admin, &done).await));

    let gone_ones = "SELECT count(*) FROM roka.removal WHERE account_id = $1::text::uuid";
    let removals = app.sql::<i64>(gone_ones, &[&account]).await[0];
    shop.sets("cold.on", json!(false)).await;
    app.rounds().await;
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka_cold.forget").await, 0);
    assert!(app.sql::<i64>(gone_ones, &[&account]).await[0] > removals);
    let seen = admin.get("/api/old").await.ok();
    assert_eq!(seen["leaving"], json!({"people": 0, "blocks": 0}));
    let after = staff().await.get(&ever(&his)).await.ok();
    assert_eq!(after, gone);
    assert_eq!(staff().await.get(&ever(&hers)).await.ok(), was);
    assert!(!whence(scrolled(admin, &done).await));

    admin.post("/api/old/unpack-all", json!({})).await.ok();
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka_cold.block").await, 0);
    let left =
        "SELECT count(*) FROM shop.orders WHERE address <> '' AND customer_id = $1::text::uuid";
    assert_eq!(app.sql::<i64>(left, &[&account]).await, [0]);
    let left = "SELECT count(*) FROM roka.audit WHERE account_id = $1::text::uuid AND (address IS NOT NULL OR agent <> '')";
    assert_eq!(app.sql::<i64>(left, &[&account]).await, [0]);
}

#[tokio::test]
async fn whoever_leaves_goes_from_what_is_pressed_too() {
    one_leaves(whole()).await;
}

#[tokio::test]
async fn whoever_leaves_goes_where_the_lines_alone_are_pressed() {
    one_leaves(shop::app()).await;
}

/// What somebody was told goes with him, out of the same blocks in which what others were told stays.
#[tokio::test]
async fn what_he_was_told_goes_with_him_out_of_blocks() {
    let shop = Shop::open_as(whole(), &[]).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let other = app.sign_up("eve@example.com").await;
    let (his, hers) = (who.account().await, other.account().await);
    app.sql::<i32>(
        "WITH told AS (INSERT INTO roka_notices.notice (id, account_id, kind, said, at, shown, read_at) SELECT gen_random_uuid(), a::uuid, 'x', '{\"plain\": \"x\"}'::jsonb, $2::timestamptz, true, $2::timestamptz FROM generate_series(1, 120), unnest($1::text[]) a RETURNING id, account_id) INSERT INTO roka_notices.sent (notice_id, channel, account_id, kind, outcome, at) SELECT id, 'mail', account_id, 'x', 'sent', $2 FROM told RETURNING 1",
        &[&vec![his.clone(), hers.clone()], &app.now()],
    )
    .await;
    app.later(DAY * 200);
    shop.sets("notices.warm_after_days", json!(100)).await;
    shop.sets("notices.cold_after_days", json!(150)).await;
    let eve = async || {
        app.anyone()
            .signed_in("eve@example.com", roka_testing::PASSWORD)
            .await
    };
    let was = scrolled(&eve().await, "/api/me/notices?").await;
    assert!(was.len() >= 120);
    presses(&shop).await;
    let left = "SELECT count(*) FROM roka_notices.notice WHERE kind = 'x'";
    assert_eq!(shop.n(left).await, 0);
    let rows = "SELECT coalesce(sum(rows), 0)::bigint FROM roka_cold.block WHERE kind = 'notices'";
    let all = shop.n(rows).await;
    assert!(all >= 480);

    bob(app).await.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    assert_eq!(scrolled(&eve().await, "/api/me/notices?").await, was);
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka_cold.forget").await, 0);
    assert!(shop.n(rows).await <= all - 240);
    assert_eq!(scrolled(&eve().await, "/api/me/notices?").await, was);
}

#[tokio::test]
async fn what_an_old_key_sealed_in_a_block_is_sealed_by_the_new_one() {
    let old = format!("old:{}", "cd".repeat(32));
    let shop = Shop::open_as(whole(), &[("APP_KEYS", &old)]).await;
    let who = shop.app.sign_up("bob@example.com").await;
    let id = shop.ordered(&who, true).await;
    shop.app.later(DAY * 200);
    presses(&shop).await;
    let (old, new) = (old, format!("new:{}", "ef".repeat(32)));
    let both = format!("{new},{old}");
    let changed = shop.app.again(whole(), &[("APP_KEYS", &both)]).await;
    let program = &changed.program;
    assert_eq!(program.sealed_by_older().await.unwrap().1, 1);
    let phone = format!("/api/orders/{id}/phone");
    let was = bob(&changed).await.get(&phone).await.ok();
    let done = program.seal_anew().await.unwrap();
    let phones = done.iter().find(|(at, _)| at.table == "shop.orders");
    let (_, phones) = phones.unwrap();
    assert_eq!((phones.rows, phones.shut.len()), (1, 0));
    assert_eq!(program.sealed_by_older().await.unwrap(), (0, 0));
    let later = changed.again(whole(), &[("APP_KEYS", &new)]).await;
    assert_eq!(bob(&later).await.get(&phone).await.ok(), was);
}

/// What is pressed becomes what its table is: seen by the migration, or said by it; where neither, the migration does not run.
#[tokio::test]
async fn what_is_pressed_becomes_what_its_table_is() {
    const FILES: [File; 4] = [
        File {
            name: "0001_more.sql",
            sql: "ALTER TABLE shop.orders ADD COLUMN remark text; ALTER TABLE shop.orders ADD COLUMN kept text NOT NULL DEFAULT 'none'",
        },
        File {
            name: "0002_called.sql",
            sql: "ALTER TABLE shop.orders RENAME COLUMN remark TO note",
        },
        File {
            name: "0003_type.sql",
            sql: "ALTER TABLE shop.orders ALTER kept DROP DEFAULT, ALTER kept TYPE integer USING length(kept);
                SELECT roka.pressed_becomes('shop.orders', '{\"kept\": \"length(old.kept)\", \"note\": \"old.status || old.kept\"}')",
        },
        File {
            name: "0004_twice.sql",
            sql: "ALTER TABLE shop.orders ADD COLUMN twice integer GENERATED ALWAYS AS (kept * 2) STORED",
        },
    ];
    const FIRST: Set = Set {
        name: "later",
        files: &[FILES[0], FILES[1]],
    };
    const NOT_SAID: [(&str, &str); 4] = [
        (
            "ALTER TABLE shop.orders ALTER kept DROP DEFAULT, ALTER kept TYPE integer USING length(kept)",
            "what they become is not said",
        ),
        (
            "UPDATE ONLY shop.orders SET note = 'x'",
            "what they become is not said",
        ),
        (
            "SELECT roka.pressed_becomes('shop.orders', '{\"note\": \"old.nothing\"}')",
            "cannot be made",
        ),
        (
            "ALTER TABLE shop.orders RENAME TO others",
            "is gone or has another name",
        ),
    ];
    let shop = Shop::open_as(whole(), &[]).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let id = shop.ordered(&who, true).await;
    app.later(DAY * 200);
    presses(&shop).await;
    let who = bob(app).await;
    let was = who.get(&format!("/api/orders/{id}")).await.ok();
    let owner = app.settings().iter();
    let mut owner = owner.filter(|(name, _)| name == "APP_DATABASE_URL_OWNER");
    let owner = &owner.next().unwrap().1;
    let shapes = "SELECT count(*) FROM roka_cold.shape WHERE \"table\" = 'shop.orders'";

    let runs = async |set: Set| migrate_watched(owner, &[set], &[], &Reshapes).await;
    runs(FIRST).await.unwrap();
    assert_eq!(shop.n(shapes).await, 3);
    for (nth, (sql, why)) in NOT_SAID.into_iter().enumerate() {
        let name = ["a.sql", "b.sql", "c.sql", "d.sql"][nth];
        let files = Box::leak(Box::new([File { name, sql }]));
        let set = Set {
            name: "wrong",
            files,
        };
        let said = runs(set).await.unwrap_err().to_string();
        assert!(said.contains(why), "{sql}: {said}");
    }
    assert_eq!(shop.n(shapes).await, 3);
    let whole = Set {
        name: "later",
        files: &FILES,
    };
    runs(whole).await.unwrap();
    let order = format!("/api/orders/{id}");
    assert_eq!(bob(app).await.get(&order).await.ok(), was);

    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n(shapes).await, 1);
    assert_eq!(bob(app).await.get(&order).await.ok(), was);
    shop.sets("cold.on", json!(false)).await;
    let admin = app.admin().await;
    admin.post("/api/old/unpack-all", json!({})).await.ok();
    app.program.run_round("roka.cold").await.unwrap();
    let is = "SELECT concat_ws(' ', note, kept, twice) FROM shop.orders WHERE id = $1::text::uuid";
    assert_eq!(app.sql::<String>(is, &[&id]).await, ["cancellednone 4 8"]);
}

/// One that is spoiled is never taken for one that is not there.
#[tokio::test]
async fn a_block_that_is_broken_is_said_to_be() {
    let shop = Shop::open_as(whole(), &[]).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let old = shop.ordered(&who, true).await;
    app.later(DAY * 200);
    presses(&shop).await;
    let owner = app.owner_connection().await;
    owner
        .batch_execute("SET roka.old = 'moves'; UPDATE roka_cold.block SET body = set_byte(body, 9, get_byte(body, 9) # 1)")
        .await
        .unwrap();
    let who = bob(app).await;
    for path in [
        format!("/api/orders/{old}"),
        format!("/api/orders?{EVER}&limit=5"),
    ] {
        who.get(&path).await.refused(503, "old_damaged");
    }
}

/// The second place, and what is pressed on its way there.
struct Far {
    shop: Shop,
    at: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

const HERE: &str = "SELECT count(*) FROM roka_cold.block WHERE body IS NOT NULL";
const PACKS: &str = "SELECT count(*) FROM roka_cold.pack";

impl Far {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("cold");
        std::fs::create_dir(&at).unwrap();
        let set = [("APP_FILES_COLD", at.to_str().unwrap())];
        Self {
            shop: Shop::open_as(whole(), &set).await,
            at,
            _dir: dir,
        }
    }
    async fn round(&self) -> PacksWent {
        follow_packs(self.shop.app.context(), Some(1), || true)
            .await
            .unwrap()
    }
    /// A backup has all there is.
    async fn carried(&self) {
        let cx = self.shop.app.context();
        let all = packs_kept(&cx.write.get().await.unwrap(), false)
            .await
            .unwrap();
        let all: Vec<_> = all.into_iter().map(|one| (one.name, one.sum)).collect();
        packs_carried(cx, &all).await.unwrap();
    }
    fn packs(&self) -> Vec<std::path::PathBuf> {
        let all = std::fs::read_dir(&self.at).unwrap();
        let all = all.map(|one| one.unwrap().path());
        let is_pack = |at: &std::path::PathBuf| {
            let name = at.file_name().unwrap().to_str().unwrap();
            name.starts_with("pack-")
        };
        all.filter(is_pack).collect()
    }
    async fn told(&self) -> (Value, String) {
        let admin = self.shop.app.admin().await;
        let seen = admin.get("/api/old").await.ok();
        let lacks = seen["lacks"].as_array().unwrap().iter();
        let lacks: Vec<_> = lacks.filter_map(|one| one["code"].as_str()).collect();
        (seen["packs"].clone(), lacks.join(" "))
    }
}

/// What is pressed goes to the second place once a backup has it, is read from there, and what is wrong there is said and put right.
#[tokio::test]
async fn blocks_lie_in_the_second_place_and_are_read_from_there() {
    let far = Far::new().await;
    let app = &far.shop.app;
    let who = app.sign_up("bob@example.com").await;
    let old = far.shop.ordered(&who, true).await;
    app.later(DAY * 200);
    let was = text(&far.shop).await;
    presses(&far.shop).await;
    let before = seen(&bob(app).await, &old).await;
    app.program.run_round("roka.packs").await.unwrap();
    assert_eq!(far.shop.n(PACKS).await, 0);
    assert!(far.told().await.1.contains("backup_not_set"));

    let went = far.round().await;
    assert_eq!((went.away, went.written, went.blocks), (false, 1, 0));
    assert_eq!((far.packs().len(), far.shop.n(HERE).await), (1, 1));
    far.carried().await;
    assert_eq!(far.round().await.blocks, 1);
    assert_eq!(far.shop.n(HERE).await, 0);
    let (packs, lacks) = far.told().await;
    assert_eq!((&packs["n"], &packs["wrong"]), (&json!(1), &json!(0)));
    assert!(!lacks.contains("backup_not_set"), "{lacks}");
    // A program that has undone none of it before.
    let anew = async || app.again(whole(), &[]).await;
    assert_eq!(seen(&bob(&anew().await).await, &old).await, before);
    assert_eq!(all_of(&bob(&anew().await).await, EVER).await, [&*old]);

    let pack = far.packs().remove(0);
    let name = pack.file_name().unwrap().to_str().unwrap().to_owned();
    let (path, aside) = (format!("/api/orders/{old}"), far.at.with_extension("aside"));
    let refused = async |code: &str| {
        let app = anew().await;
        bob(&app).await.get(&path).await.refused(503, code);
    };
    std::fs::rename(&far.at, &aside).unwrap();
    refused("old_away").await;
    std::fs::create_dir(&far.at).unwrap();
    refused("old_away").await;
    app.later(DAY);
    assert!(far.round().await.away);
    assert_eq!(far.shop.n(PACKS).await, 1);
    std::fs::remove_dir_all(&far.at).unwrap();
    std::fs::rename(&aside, &far.at).unwrap();

    let bytes = std::fs::read(&pack).unwrap();
    let mut spoiled = bytes.clone();
    spoiled[9] ^= 1;
    for spoils in [None, Some(&spoiled)] {
        match spoils {
            None => std::fs::remove_file(&pack).unwrap(),
            Some(spoiled) => std::fs::write(&pack, spoiled).unwrap(),
        }
        refused("old_damaged").await;
        app.later(DAY);
        assert_eq!(far.round().await.wrong, [name.as_str()]);
        assert_eq!(far.told().await.0["wrong"], json!(1));
        let cx = app.context();
        assert!(!mend_pack(cx, &name, spoiled.clone()).await.unwrap());
        assert!(mend_pack(cx, &name, bytes.clone()).await.unwrap());
        assert_eq!(far.told().await.0["wrong"], json!(0));
    }
    assert_eq!(seen(&bob(&anew().await).await, &old).await, before);

    // One that nobody here knows is said, and stays.
    let stray = far.at.join("pack-another");
    std::fs::write(&stray, &bytes).unwrap();
    app.later(DAY);
    far.round().await;
    let unknown = "SELECT packs_unknown FROM roka.old_state";
    assert_eq!(far.shop.n(unknown).await, 1);

    // Out of it again: it goes there once no backup has it.
    far.shop.sets("cold.on", json!(false)).await;
    let admin = app.admin().await;
    admin.post("/api/old/unpack-all", json!({})).await.ok();
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(text(&far.shop).await, was);
    far.round().await;
    app.later(DAY * 91);
    far.round().await;
    assert!(pack.exists());
    packs_in_copies(app.context(), &[]).await.unwrap();
    far.round().await;
    assert_eq!((pack.exists(), stray.exists()), (false, true));
    assert_eq!(far.shop.n(PACKS).await, 0);
}

/// Whoever leaves goes from the second place too: the pack is written again without him, under its name.
#[tokio::test]
async fn whoever_leaves_goes_from_the_second_place_too() {
    let far = Far::new().await;
    let app = &far.shop.app;
    let who = app.sign_up("bob@example.com").await;
    let other = app.sign_up("eve@example.com").await;
    let his = far.shop.ordered(&who, true).await;
    let hers = far.shop.ordered(&other, true).await;
    app.later(DAY * 200);
    presses(&far.shop).await;
    far.round().await;
    far.carried().await;
    far.round().await;
    assert_eq!(far.shop.n(HERE).await, 0);
    let edition = |at: &std::path::Path| {
        let lines = whole_pack(&std::fs::read(at).unwrap()).unwrap();
        lines.iter().map(|one| one.edition).collect::<Vec<_>>()
    };
    let pack = far.packs().remove(0);
    assert_eq!(edition(&pack), [1]);

    bob(app).await.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    app.program.run_round("roka.cold").await.unwrap();
    let admin = app.admin().await;
    let leaving = async || admin.get("/api/old").await.ok()["leaving"].clone();
    assert_eq!(leaving().await, json!({"people": 0, "blocks": 1}));
    assert_eq!(far.round().await.written, 1);
    assert_eq!(leaving().await, json!({"people": 0, "blocks": 0}));
    assert_eq!((far.packs(), edition(&pack)), (vec![pack.clone()], vec![2]));
    assert_eq!(far.shop.n(HERE).await, 1);
    far.carried().await;
    far.round().await;
    assert_eq!(far.shop.n(HERE).await, 0);
    let staff = app.anyone();
    let staff = staff
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    for (id, address) in [(&his, ""), (&hers, "1 High Street")] {
        let order = staff.get(&format!("/api/orders/{id}")).await.ok();
        assert_eq!(order["order"]["address"], json!(address));
    }
}

/// The second place becomes another: packs go along, are read from the one before until that is cleared, and nothing is left there of
/// whoever leaves meanwhile.
#[tokio::test]
async fn packs_go_along_to_another_second_place() {
    let far = Far::new().await;
    let app = &far.shop.app;
    let who = app.sign_up("bob@example.com").await;
    let other = app.sign_up("eve@example.com").await;
    far.shop.ordered(&who, true).await;
    let hers = far.shop.ordered(&other, true).await;
    app.later(DAY * 200);
    presses(&far.shop).await;
    far.round().await;
    far.carried().await;
    far.round().await;
    assert_eq!(far.shop.n(HERE).await, 0);

    let to = far.at.with_extension("next");
    std::fs::create_dir(&to).unwrap();
    let places = [&far.at, &to].map(|at| Place::open(at.to_str().unwrap()).unwrap());
    let both = (&places[0], &places[1]);
    let url = app
        .settings()
        .iter()
        .rfind(|(name, _)| name == "APP_DATABASE_URL");
    let db = roka_database::single(&url.unwrap().1).await.unwrap();
    let known = packs_kept(&db, false).await.unwrap().into_iter();
    let known: moving::Known = known.map(|one| (one.name, one.size)).collect();
    let went = moving::copy(&db, both, false, &known, |_| ())
        .await
        .unwrap();
    assert_eq!(went.lost, Vec::<String>::new());
    let before = far.packs().remove(0);
    let now = to.join(before.file_name().unwrap());
    let bytes = std::fs::read(&before).unwrap();
    assert_eq!(std::fs::read(&now).unwrap(), bytes);
    std::fs::remove_file(&now).unwrap();
    let cleared = moving::clear(&db, both, &known, true, |_| ()).await;
    assert!(cleared.is_err() && before.exists());
    drop(db);

    let set = [
        ("APP_FILES_COLD", to.to_str().unwrap()),
        ("APP_FILES_COLD_WAS", far.at.to_str().unwrap()),
    ];
    let app = app.again(whole(), &set).await;
    let staff = app.anyone();
    let staff = staff
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    let path = format!("/api/orders/{hers}");
    assert_eq!(staff.get(&path).await.status, 200);
    std::fs::write(&now, &bytes).unwrap();

    bob(&app).await.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    app.program.run_round("roka.cold").await.unwrap();
    let went = follow_packs(app.context(), Some(1), || true).await.unwrap();
    assert_eq!((went.away, went.written), (false, 1));
    assert!(!before.exists());
    assert_ne!(std::fs::read(&now).unwrap(), bytes);
    assert_eq!(staff.get(&path).await.status, 200);
}

/// What stands above one of a list, read upward from it.
async fn above(who: &Client, path: &str, one: &Value) -> Vec<Value> {
    let id = one["id"].as_str().unwrap();
    let mut page = who.get(&format!("{path}&around={id}")).await.ok();
    let at = usize::try_from(page["at"].as_u64().unwrap()).unwrap();
    assert_eq!(&page["data"][at], one);
    let mut all = page["data"].as_array().unwrap()[..at].to_vec();
    while let Some(cursor) = page["prev_cursor"].as_str() {
        page = who.get(&format!("{path}&cursor={cursor}")).await.ok();
        all.splice(0..0, page["data"].as_array().unwrap().iter().cloned());
    }
    all
}

async fn scrolled(who: &Client, path: &str) -> Vec<Value> {
    let mut all = Vec::new();
    let mut after = String::new();
    loop {
        let page = who.get(&format!("{path}{after}")).await.ok();
        all.extend(page["data"].as_array().unwrap().iter().cloned());
        let Some(next) = page["next_cursor"].as_str() else {
            return all;
        };
        after = format!("&cursor={next}");
    }
}
