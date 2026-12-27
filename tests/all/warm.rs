//! What is old is put aside and brought back: nothing of it is lost, and it is looked at as ever.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::{
    App,
    core::{Action, Caller, Id},
    prelude::Tx,
};
use roka_testing::{Client, SignedDuration, TestApp, Value, json};

use tokio::sync::Notify;
use uuid::Uuid;

use crate::shop::{open_store, order};

/// Longer than whoever comes second takes to stand where he has to wait.
const HELD: std::time::Duration = std::time::Duration::from_millis(400);
pub(crate) const DAY: SignedDuration = SignedDuration::from_hours(24);
/// All there is of the orders, wherever they are.
const ALL: &str = "SELECT coalesce(md5(string_agg(t.x, ',' ORDER BY t.x)), '') FROM (SELECT o::text AS x FROM shop.orders o UNION ALL SELECT l::text FROM shop.order_lines l) t";
const HOT: &str = "SELECT count(*) FROM ONLY shop.orders";
const WARM: &str = "SELECT count(*) FROM shop.orders WHERE tableoid <> 'shop.orders'::regclass";

pub(crate) struct Shop {
    pub app: TestApp,
    pub store: String,
    pub product: String,
}

impl Shop {
    pub async fn open() -> Self {
        Self::open_with(&[]).await
    }
    async fn open_with(settings: &[(&str, &str)]) -> Self {
        Self::open_as(shop::app(), settings).await
    }
    pub async fn open_as(it: App, settings: &[(&str, &str)]) -> Self {
        let mut all = vec![("APP_REGISTRATION", "open")];
        all.extend(settings);
        let app = TestApp::start(it, &all).await;
        let (_, store, product) = open_store(&app, "manager@example.com", 1000).await;
        Self {
            app,
            store,
            product,
        }
    }
    pub async fn sets(&self, name: &str, value: Value) {
        let at = format!("/api/settings/{name}");
        let set = json!({"value": value});
        self.app.admin().await.put(&at, set).await.ok();
    }
    /// At any hour, with room enough, thirty days after an order came to nothing.
    pub async fn on(&self) {
        let all_day = json!({"from": "00:00:00", "to": "00:00:00"});
        self.sets("old.hours", all_day).await;
        self.sets("old.database_most", json!(1000)).await;
        self.sets("orders.warm_after_days", json!(30)).await;
        self.sets("warm.on", json!(true)).await;
    }
    pub async fn n(&self, sql: &str) -> i64 {
        self.app.sql::<i64>(sql, &[]).await[0]
    }
    async fn all(&self) -> String {
        self.app.sql::<String>(ALL, &[]).await.remove(0)
    }
    async fn round(&self) {
        self.app.program.run_round("roka.warm").await.unwrap();
    }
    pub async fn ordered(&self, who: &Client, cancelled: bool) -> String {
        let made = who
            .post("/api/orders", order(&self.store, &self.product, 1))
            .await
            .ok();
        let id = made["order"]["id"].as_str().unwrap().to_owned();
        if cancelled {
            who.post(&format!("/api/orders/{id}/cancel"), json!({}))
                .await
                .ok();
        }
        id
    }
    /// So many that came to nothing `days` ago, each with a line.
    pub async fn many(&self, n: i32, days: i64) {
        let who = self.app.anyone();
        let who = who
            .signed_in("manager@example.com", roka_testing::PASSWORD)
            .await
            .account()
            .await;
        let sql = "WITH made AS (INSERT INTO shop.orders (id, customer_id, store_id, status, total, total_currency, placed_at, address)
             SELECT gen_random_uuid(), $1::text::uuid, $2::text::uuid, 'cancelled', n, 'EUR', $3::timestamptz - n * interval '1 minute', 'x' FROM generate_series(1, $4) n RETURNING id)
             INSERT INTO shop.order_lines (order_id, product, quantity, price, price_currency) SELECT id, $5::text::uuid, 1, 1, 'EUR' FROM made RETURNING 1";
        let at = self.app.now() - DAY * i32::try_from(days).unwrap();
        self.app
            .sql::<i32>(sql, &[&who, &self.store, &at, &n, &self.product])
            .await;
    }
}

pub(crate) async fn bob(app: &TestApp) -> Client {
    app.anyone()
        .signed_in("bob@example.com", roka_testing::PASSWORD)
        .await
}

#[tokio::test]
async fn what_is_old_is_put_aside_looked_at_as_ever_and_brought_back() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let (old, open) = (
        shop.ordered(&who, true).await,
        shop.ordered(&who, false).await,
    );
    app.later(DAY * 40);
    // Off, nothing moves; on, neither, while it is not said when and how much room there is.
    shop.round().await;
    shop.sets("warm.on", json!(true)).await;
    shop.sets("orders.warm_after_days", json!(30)).await;
    shop.round().await;
    let admin = app.admin().await;
    let seen = admin.get("/api/old").await.ok();
    let lacks: Vec<&str> = seen["lacks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["code"].as_str().unwrap())
        .collect();
    assert_eq!(lacks, ["hours_not_set", "room_unknown", "files_not_set"]);
    assert_eq!(shop.n(HOT).await, 2);
    assert_eq!(
        shop.n("SELECT count(*) FROM pg_class WHERE relnamespace = 'roka_warm'::regnamespace")
            .await,
        0
    );
    let before = shop.all().await;
    shop.on().await;
    shop.round().await;
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (1, 1));
    assert_eq!(shop.all().await, before);

    let who = bob(app).await;
    let path = format!("/api/orders/{old}");
    let shown = who.get(&path).await.ok();
    assert_eq!(
        shown["order"]["old"]["may_bring_back"],
        json!(false),
        "{shown}"
    );
    assert_eq!(shown["lines"].as_array().unwrap().len(), 1);
    who.post(&format!("{path}/cancel"), json!({}))
        .await
        .refused(422, "record_is_old");
    let to = json!({"address": "2 Low Street"});
    who.put(&format!("{path}/address"), to)
        .await
        .refused(422, "record_is_old");

    // A list has it where a date narrows it, and else says that there is some.
    let list = who.get("/api/orders").await.ok();
    assert_eq!(ids(&list), [open.as_str()]);
    assert_eq!(list["old"], json!({"listed": false, "ids": []}));
    let list = who
        .get("/api/orders?placed_at=2000-01-01T00:00:00Z..")
        .await
        .ok();
    assert_eq!(ids(&list).len(), 2);
    assert_eq!(list["old"], json!({"listed": true, "ids": [old]}));
    let list = who.get(&format!("/api/orders?id={old}")).await.ok();
    assert_eq!(ids(&list), [old.as_str()]);

    let back = json!({"kind": "order", "id": old});
    who.post("/api/old/bring-back", back.clone())
        .await
        .refused(403, "not_allowed");
    let admin = app.admin().await;
    let about = |id: &str| json!({"kind": "order", "id": id});
    admin
        .post("/api/old/bring-back", about(&open))
        .await
        .refused(422, "record_is_not_old");
    admin.post("/api/old/bring-back", back).await.ok();
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (2, 0));
    assert_eq!(shop.all().await, before);
    // It is counted anew from that day.
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 0);
    app.later(DAY * 31);
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 1);
    let said =
        "SELECT count(*) FROM roka.audit WHERE action = 'old.put_away' AND detail->>'of' = 'order'";
    assert_eq!(shop.n(said).await, 2);
}

pub(crate) fn ids(list: &Value) -> Vec<&str> {
    let all = list["data"].as_array().unwrap();
    all.iter().map(|one| one["id"].as_str().unwrap()).collect()
}

/// Whose an order is points to his account, on either side, and the row of an account goes from neither.
#[tokio::test]
async fn what_points_to_an_account_does_so_on_both_sides() {
    let shop = Shop::open().await;
    let who = shop.app.sign_up("bob@example.com").await;
    shop.ordered(&who, true).await;
    let his = who.account().await;
    shop.app.later(DAY * 40);
    shop.on().await;
    shop.round().await;
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (0, 1));
    let points = "SELECT count(*) FROM pg_constraint WHERE contype = 'f' AND confrelid = 'roka_accounts.account'::regclass AND conrelid = 'roka_warm.\"shop.orders\"'::regclass";
    assert_eq!(shop.n(points).await, 1);
    let owner = shop.app.owner_connection().await;
    let gone = format!("DELETE FROM roka_accounts.account WHERE id = '{his}'");
    let no = owner.batch_execute(&gone).await.unwrap_err();
    assert_eq!(no.code().unwrap().code(), "23503", "{no}");
}

/// What could be done to it is told, and that it is not, for it is old.
#[tokio::test]
async fn nothing_is_done_to_what_is_old_until_it_is_brought_back() {
    let shop = Shop::open().await;
    let who = shop.app.sign_up("bob@example.com").await;
    let id = shop.ordered(&who, false).await;
    let path = format!("/api/orders/{id}");
    let clerk = shop.app.sign_up("clerk@example.com").await;
    let store = Some(("store", shop.store.as_str()));
    shop.app
        .grant(&clerk.account().await, "store_clerk", store)
        .await;
    clerk.post(&format!("{path}/payment"), json!({})).await.ok();
    shop.app.later(DAY * 40);
    shop.on().await;
    shop.round().await;
    let manager = shop.app.anyone();
    let manager = manager
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    let shown = manager.get(&path).await.ok();
    assert_eq!(
        shown["order"]["can"],
        json!([{"name": "refund", "code": "record_is_old"}]),
        "{shown}"
    );
    let refund = async || {
        let at = format!("{path}/refund");
        manager.post(&at, json!({})).await
    };
    refund().await.refused(422, "record_is_old");
    let back = json!({"kind": "order", "id": id});
    let admin = shop.app.admin().await;
    admin.post("/api/old/bring-back", back).await.ok();
    refund().await.ok();
}

#[tokio::test]
async fn it_follows_what_is_set_and_all_comes_back_when_somebody_says_so() {
    let shop = Shop::open().await;
    shop.many(450, 100).await;
    shop.many(30, 50).await;
    let before = shop.all().await;
    shop.on().await;
    shop.sets("orders.warm_after_days", json!(90)).await;
    shop.round().await;
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (30, 450));
    let admin = shop.app.admin().await;
    let would = async |value: &str| {
        let at = format!("/api/old/would?setting=orders.warm_after_days&value={value}");
        let said = admin.get(&at).await.ok();
        (
            said["put_away"]["n"].as_i64().unwrap(),
            said["come_back"]["n"].as_i64().unwrap(),
        )
    };
    assert_eq!(would("40").await, (30, 0));
    assert_eq!(would("200").await, (0, 450));
    shop.sets("orders.warm_after_days", json!(40)).await;
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 480);
    shop.sets("orders.warm_after_days", json!(90)).await;
    shop.round().await;
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (30, 450));

    let all_back = || admin.post("/api/old/bring-back-all", json!({}));
    all_back().await.refused(422, "old_is_on");
    shop.sets("warm.on", json!(false)).await;
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 450);
    all_back().await.ok();
    shop.app.rounds().await;
    assert_eq!((shop.n(HOT).await, shop.all().await), (480, before));
    let left = "SELECT count(*) FROM pg_class WHERE relnamespace = 'roka_warm'::regnamespace";
    assert_eq!(shop.n(left).await, 0);
    let seen = admin.get("/api/old").await.ok();
    assert_eq!(seen["returns"], Value::Null);
}

/// What something points to stays where it is and keeps back no other.
#[tokio::test]
async fn what_something_points_to_stays_and_whoever_looks_after_it_sees_by_what() {
    let shop = Shop::open().await;
    shop.many(450, 100).await;
    for sql in [
        "CREATE TABLE shop.claims (order_id uuid REFERENCES shop.orders)",
        "INSERT INTO shop.claims SELECT id FROM shop.orders ORDER BY placed_at LIMIT 250",
    ] {
        shop.app.sql::<i32>(sql, &[]).await;
    }
    shop.on().await;
    shop.round().await;
    assert_eq!((shop.n(HOT).await, shop.n(WARM).await), (250, 200));
    let seen = shop.app.admin().await.get("/api/old").await.ok();
    let of = seen["kinds"].as_array().unwrap();
    let of = of.iter().find(|one| one["kind"] == "order").unwrap();
    assert_eq!(of["held"], json!([{"by": "shop.claims", "n": 250}]));
    assert_eq!(of["due"], json!({"n": 250, "more": false}));
}

/// One function of the database takes it from the one side to the other: the program itself can do nothing to what is old, nor say
/// what goes.
#[tokio::test]
async fn nothing_but_one_function_takes_anything_away() {
    let shop = Shop::open().await;
    shop.many(5, 100).await;
    shop.on().await;
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 5);
    let runs = shop.app.context().write.get().await.unwrap();
    for sql in [
        "DELETE FROM roka_warm.\"shop.orders\"",
        "TRUNCATE roka_warm.\"shop.orders\"",
        "UPDATE roka_warm.\"shop.orders\" SET total = 0",
        "INSERT INTO roka_warm.\"shop.orders\" SELECT *, now() FROM shop.orders",
        "UPDATE shop.orders SET total = 0",
        "DELETE FROM shop.order_lines",
        "UPDATE roka.warm_link SET live = false",
        "INSERT INTO roka.warm_link (kind, nth, \"table\", live) VALUES ('order', 99, 'shop.stores', true)",
        "SELECT * FROM roka.warm_move('store', ARRAY(SELECT id FROM shop.stores), true, now())",
    ] {
        assert!(runs.execute(sql, &[]).await.is_err(), "{sql}");
    }
    assert_eq!(shop.n(WARM).await, 5);
    // Into a block and out of it goes only what was compared with what is there.
    let taken = "SELECT string_agg(p.proname, ' ' ORDER BY p.proname) FROM pg_proc p WHERE p.prosecdef AND p.prosrc ~* 'delete\\s+from\\s+%' AND has_function_privilege('roka_app', p.oid, 'EXECUTE')";
    let taken = shop.app.sql::<String>(taken, &[]).await;
    assert_eq!(taken, ["cold_back cold_press warm_move"]);
    let unmade = runs.query_one("SELECT roka.warm_unmake()", &[]).await;
    assert!(!unmade.unwrap().get::<_, bool>(0));
    assert_eq!(shop.n(WARM).await, 5);
}

/// Broken off at any point, all of a batch is where it was.
#[tokio::test]
async fn a_break_in_the_middle_leaves_all_as_it_was() {
    let shop = Shop::open().await;
    shop.many(200, 100).await;
    shop.on().await;
    let before = shop.all().await;
    let owner = shop.app.owner_connection().await;
    let move_all =
        "SELECT moved FROM roka.warm_move('order', ARRAY(SELECT id FROM shop.orders), $1, now())";
    owner
        .query_one("SELECT roka.warm_make('order')", &[])
        .await
        .unwrap();
    for away in [true, false] {
        let hot = shop.n(HOT).await;
        let cuts = shop.app.owner_connection().await;
        let id: i32 = cuts
            .query_one("SELECT pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);
        cuts.batch_execute("BEGIN").await.unwrap();
        cuts.query_one(move_all, &[&away]).await.unwrap();
        owner
            .execute("SELECT pg_terminate_backend($1)", &[&id])
            .await
            .unwrap();
        while owner
            .query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE pid = $1",
                &[&id],
            )
            .await
            .unwrap()
            .get::<_, i64>(0)
            > 0
        {
            tokio::task::yield_now().await;
        }
        assert_eq!((shop.n(HOT).await, shop.all().await), (hot, before.clone()));
        let moved: i64 = owner.query_one(move_all, &[&away]).await.unwrap().get(0);
        assert_eq!(moved, 200);
        assert_eq!(shop.all().await, before);
    }
}

/// Both ways at once, and somebody who changes one of them meanwhile: each is there once, as it was last written.
#[tokio::test]
async fn moving_both_ways_while_somebody_works_loses_and_doubles_nothing() {
    let shop = Shop::open().await;
    shop.many(400, 100).await;
    let owner = shop.app.owner_connection().await;
    owner
        .query_one("SELECT roka.warm_make('order')", &[])
        .await
        .unwrap();
    let sum = "SELECT sum(total)::bigint FROM shop.orders";
    let before = shop.n(sum).await;
    let moves = async |away: bool| {
        let db = shop.app.owner_connection().await;
        let side = if away {
            "ONLY shop.orders"
        } else {
            "roka_warm.\"shop.orders\""
        };
        let sql = format!(
            "SELECT moved FROM roka.warm_move('order', ARRAY(SELECT id FROM {side} ORDER BY random() LIMIT 20), $1, now())"
        );
        let mut moved = 0;
        for _ in 0..60 {
            // One that waited for the other in a circle, or found it gone, comes again.
            if let Ok(row) = db.query_one(&sql, &[&away]).await {
                moved += row.get::<_, i64>(0);
            }
        }
        moved
    };
    let changes = async {
        let db = shop.app.owner_connection().await;
        let mut changed = 0_i64;
        for _ in 0..200 {
            let sql = "UPDATE shop.orders SET total = total + 1 WHERE id = (SELECT id FROM ONLY shop.orders ORDER BY random() LIMIT 1) AND tableoid = 'shop.orders'::regclass";
            if let Ok(n) = db.execute(sql, &[]).await {
                changed += i64::try_from(n).unwrap();
            }
        }
        changed
    };
    let (away, back, changed) = tokio::join!(moves(true), moves(false), changes);
    assert!(
        away > 0 && back > 0 && changed > 0,
        "{away} {back} {changed}"
    );
    let once = "SELECT count(DISTINCT id) FROM shop.orders";
    assert_eq!(
        (
            shop.n(once).await,
            shop.n("SELECT count(*) FROM shop.orders").await
        ),
        (400, 400)
    );
    assert_eq!(shop.n("SELECT count(*) FROM shop.order_lines").await, 400);
    assert_eq!(shop.n(sum).await, before + changed);
}

/// What was done and what people were told are put aside too, each by a setting of its own; what nobody has read stays.
#[tokio::test]
async fn the_audit_and_what_people_were_told_are_put_aside_too() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let made = |days: i32, n: i32| {
        let at = app.now() - DAY * days;
        let ids: Vec<uuid::Uuid> = (0..n).map(|_| roka_values::made(at)).collect();
        (at, ids)
    };
    for (at, ids) in [made(400, 450), made(190, 20)] {
        app.sql::<i32>(
            "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, agent) SELECT id, $2, 'test.old', 'done', '{}', 'system', 'test', '' FROM unnest($1::uuid[]) id RETURNING 1",
            &[&ids, &at],
        )
        .await;
    }
    shop.on().await;
    shop.sets("audit.warm_after_days", json!(200)).await;
    shop.round().await;
    let hot = "SELECT count(*) FROM ONLY roka.audit WHERE action = 'test.old'";
    let all = "SELECT count(*) FROM roka.audit WHERE action = 'test.old'";
    assert_eq!((shop.n(hot).await, shop.n(all).await), (20, 470));
    let found = app
        .admin()
        .await
        .get("/api/audit?action=test.old")
        .await
        .ok();
    assert!(!found["data"].as_array().unwrap().is_empty());
    let told = "SELECT count(*) FROM ONLY roka_notices.notice";
    let who = app.sign_up("bob@example.com").await.account().await;
    app.sql::<i32>(
        "INSERT INTO roka_notices.notice (id, account_id, kind, said, at, shown, read_at) SELECT gen_random_uuid(), $1::text::uuid, 'x', '\"x\"'::jsonb, $2::timestamptz, true, CASE WHEN n > 1 THEN $2::timestamptz END FROM generate_series(1, 3) n RETURNING 1",
        &[&who, &(app.now() - DAY * 400)],
    )
    .await;
    shop.sets("notices.warm_after_days", json!(200)).await;
    shop.round().await;
    assert_eq!(shop.n(told).await, 1);
}

/// Who goes is taken out of what is old as well.
#[tokio::test]
async fn whoever_goes_is_taken_out_of_what_is_old() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let order = shop.ordered(&who, false).await;
    let path = format!("/api/orders/{order}");
    let to = json!({"address": "2 Low Street"});
    who.put(&format!("{path}/address"), to).await.ok();
    who.post(&format!("{path}/cancel"), json!({})).await.ok();
    app.later(DAY * 40);
    shop.on().await;
    shop.sets("audit.warm_after_days", json!(30)).await;
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 1);
    let said = "SELECT count(*) FROM roka.audit WHERE tableoid <> 'roka.audit'::regclass AND changes::text LIKE '%High Street%'";
    assert!(shop.n(said).await > 0);
    let sql = "SELECT address FROM shop.orders WHERE id = $1::text::uuid";
    assert_eq!(app.sql::<String>(sql, &[&order]).await, ["2 Low Street"]);
    bob(app).await.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    assert_eq!(app.sql::<String>(sql, &[&order]).await, [""]);
    assert_eq!((shop.n(WARM).await, shop.n(said).await), (1, 0));
}

/// What is taken out of both sides is taken out though it moves at that very moment, whichever of the two came first.
#[tokio::test]
async fn whoever_goes_while_it_moves_leaves_nothing_behind() {
    let shop = Shop::open().await;
    let app = &shop.app;
    shop.many(20, 100).await;
    shop.on().await;
    let (caller, action) = (Caller::system("goes"), Action::new("goes"));
    let (begun, begins) = (&Notify::new(), &Notify::new());
    let goes = &async |tx: &Tx| {
        let all = tx.unchecked("whoever goes, goes from both sides");
        let anybody = Id::new(Uuid::max());
        let once_more = [("quantity", "quantity + 1")];
        all.empties(
            anybody,
            "shop.order_lines",
            "$1::uuid IS NOT NULL",
            &once_more,
        )
        .await
    };
    let first = app
        .context()
        .transaction(&caller, &action, |tx| async move {
            goes(&tx).await?;
            begun.notify_one();
            tokio::time::sleep(HELD).await;
            Ok(())
        });
    let moves = async {
        begun.notified().await;
        shop.round().await;
    };
    let (first, ()) = tokio::join!(first, moves);
    first.unwrap();
    assert_eq!(shop.n(WARM).await, 20);
    let quantities = "SELECT DISTINCT quantity::bigint FROM shop.order_lines";
    assert_eq!(app.sql::<i64>(quantities, &[]).await, [2]);

    let ids = &app.sql::<Uuid>("SELECT id FROM shop.orders", &[]).await;
    let back = app
        .context()
        .transaction(&caller, &action, |tx| async move {
            tx.bring_back("order", ids.clone(), true).await?;
            begins.notify_one();
            tokio::time::sleep(HELD).await;
            Ok(())
        });
    let then = app
        .context()
        .transaction(&caller, &action, |tx| async move {
            begins.notified().await;
            goes(&tx).await
        });
    let (back, then) = tokio::join!(back, then);
    back.unwrap();
    then.unwrap();
    assert_eq!(shop.n(WARM).await, 0);
    assert_eq!(app.sql::<i64>(quantities, &[]).await, [3]);
}

/// The files of what is old go to the second place and come back, one step after the other; broken off after any of them, each is
/// there whole.
#[tokio::test]
async fn files_follow_their_records_and_none_is_lost_on_the_way() {
    let far = tempfile::tempdir().unwrap();
    let at = far.path().join("cold");
    let set = [("APP_FILES_COLD", at.to_str().unwrap())];
    let shop = Shop::open_with(&set).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let order = shop.ordered(&who, true).await;
    let picture = who.upload("a.png", crate::shop::PIXEL.to_vec()).await.ok();
    let id = picture["id"].as_str().unwrap().to_owned();
    let ties = "UPDATE roka_files.file SET kind = 'order', record_id = $2::text::uuid WHERE id = $1::text::uuid RETURNING 1";
    app.sql::<i32>(ties, &[&id, &order]).await;
    let (here, there) = (app.files().join(&id), at.join(&id));
    let bytes = std::fs::read(&here).unwrap();
    app.later(DAY * 40);
    shop.on().await;
    shop.sets("orders.cold_after_days", json!(35)).await;
    shop.sets("cold.on", json!(true)).await;
    let round = async || app.program.run_round("files.cold").await.unwrap();
    let is = async || {
        let cold = "SELECT coalesce(cold, 'here') FROM roka_files.file";
        let cold = app.sql::<String>(cold, &[]).await.remove(0);
        (cold, here.exists(), there.exists())
    };
    let stands = |cold: &str, here: bool, there: bool| (cold.to_owned(), here, there);
    let who = bob(app).await;
    let path = format!("/api/files/{id}");
    let reads = async |status: u16| assert_eq!(who.get(&path).await.status, status);
    let lacks = async || {
        let seen = app.admin().await.get("/api/old").await.ok();
        seen["lacks"].to_string()
    };
    shop.round().await;
    // The disk is not there yet: the row went, the file stays.
    round().await;
    assert_eq!(is().await, stands("here", true, false));
    assert!(lacks().await.contains("files_away"));
    std::fs::create_dir(&at).unwrap();
    // Broken off while it was written there.
    std::fs::write(&there, &bytes[..5]).unwrap();
    round().await;
    assert_eq!(is().await, stands("comes", true, true));
    assert_eq!(std::fs::read(&there).unwrap(), bytes);
    assert!(!lacks().await.contains("files_"));
    reads(200).await;
    // What is there spoiled before the first was taken away: that one stays.
    std::fs::write(&there, &bytes[..5]).unwrap();
    round().await;
    assert_eq!(is().await, stands("comes", true, true));
    assert_eq!(std::fs::read(&there).unwrap(), bytes);
    // Broken off after it was taken away here, before that was written down.
    std::fs::remove_file(&here).unwrap();
    round().await;
    assert_eq!(is().await, stands("there", false, true));
    reads(200).await;
    // Its disk is not there, or another is in its place.
    let off = far.path().join("off");
    std::fs::rename(&at, &off).unwrap();
    reads(503).await;
    std::fs::create_dir(&at).unwrap();
    round().await;
    assert!(lacks().await.contains("files_away"));
    assert!(std::fs::read_dir(&at).unwrap().next().is_none());
    std::fs::remove_dir(&at).unwrap();
    std::fs::rename(&off, &at).unwrap();
    // The database is that of an earlier day, the files are not.
    let earlier = async |says: Option<&str>| {
        let sql = "UPDATE roka_files.file SET cold = $1 RETURNING 1";
        app.sql::<i32>(sql, &[&says]).await;
    };
    let begun_anew = async || {
        let anew = app.again(shop::app(), &[]).await;
        anew.program.run_round("files.cold").await.unwrap();
    };
    earlier(None).await;
    reads(200).await;
    begun_anew().await;
    assert_eq!(is().await, stands("there", false, true));

    let back = json!({"kind": "order", "id": order});
    let admin = app.admin().await;
    admin.post("/api/old/bring-back", back).await.ok();
    round().await;
    assert_eq!(is().await, stands("leaves", true, true));
    reads(200).await;
    round().await;
    assert_eq!(is().await, stands("here", true, false));
    assert_eq!(std::fs::read(&here).unwrap(), bytes);
    reads(200).await;
    earlier(Some("there")).await;
    reads(200).await;
    begun_anew().await;
    assert_eq!(is().await, stands("here", true, false));
}

/// More files than are looked for at once go there, and all of them come back.
#[tokio::test]
async fn many_files_follow_their_record() {
    const MANY: usize = 250;
    let far = tempfile::tempdir().unwrap();
    let set = [("APP_FILES_COLD", far.path().to_str().unwrap())];
    let shop = Shop::open_with(&set).await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let order = shop.ordered(&who, true).await;
    for _ in 0..MANY {
        who.upload("a.png", crate::shop::PIXEL.to_vec()).await.ok();
    }
    let ties =
        "UPDATE roka_files.file SET kind = 'order', record_id = $1::text::uuid RETURNING id::text";
    let ids = app.sql::<String>(ties, &[&order]).await;
    app.later(DAY * 40);
    shop.on().await;
    shop.sets("orders.cold_after_days", json!(35)).await;
    shop.sets("cold.on", json!(true)).await;
    shop.round().await;
    let round = async || {
        for _ in 0..2 {
            app.program.run_round("files.cold").await.unwrap();
        }
        let is_there = |at: &std::path::Path| ids.iter().filter(|id| at.join(id).exists()).count();
        (is_there(&app.files()), is_there(far.path()))
    };
    assert_eq!(round().await, (0, MANY));
    let back = json!({"kind": "order", "id": order});
    let admin = app.admin().await;
    admin.post("/api/old/bring-back", back).await.ok();
    assert_eq!(round().await, (MANY, 0));
}

/// What may be there once is not made a second time while the first is old, and the field is told as ever.
#[tokio::test]
async fn what_may_be_there_once_is_there_once_with_what_is_old() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let once = "CREATE UNIQUE INDEX orders_once ON shop.orders (address)";
    app.sql::<i32>(once, &[]).await;
    shop.ordered(&who, true).await;
    app.later(DAY * 40);
    shop.on().await;
    shop.round().await;
    assert_eq!(shop.n(WARM).await, 1);
    let who = bob(app).await;
    // The order and its lines are sent together, and it is told what was wrong, not that another of the two was.
    for _ in 0..20 {
        let order = order(&shop.store, &shop.product, 1);
        let again = who.post("/api/orders", order).await;
        again.refused(409, "already_exists");
        assert_eq!(again.body["faults"][0]["field"], "address");
    }
}
