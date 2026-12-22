//! The database goes away and its copy takes its place, while people order: nothing answered is lost, nothing is done twice, and
//! the system goes on by itself within seconds. It is told where both are, and the command that ends the first.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use roka_testing::{PASSWORD, TestApp, json};

/// A report reads the copy and has what was ordered just before it; where the copy stands still, the database itself has it.
async fn reports_are_never_old(first: &TestApp, copy: &str, store: &str, product: &str) {
    let (server, _) = copy.rsplit_once('/').unwrap();
    let there = format!("{server}/{}", first.database());
    let reads = there.replace("postgres:dev@", "roka_app:dev@");
    let settings = [
        ("APP_DATABASE_URL_REPORTS", reads.as_str()),
        ("APP_REPORTS_WAIT", "200ms"),
    ];
    let app = first.again(shop::app(), &settings).await;
    let anyone = app.anyone();
    let bob = anyone.signed_in("bob@example.com", PASSWORD).await;
    let anyone = app.anyone();
    let manager = anyone.signed_in("manager@example.com", PASSWORD).await;
    let order = json!({"store_id": store, "lines": [{"product_id": product, "quantity": 1}], "address": "1 High Street", "phone": "+44 20 7946 0000"});
    let on_copy = roka_database::single(&there).await.unwrap();
    for n in 1..=20 {
        bob.post("/api/orders", order.clone()).await.ok();
        let counted = manager.get("/api/orders/by-status").await.ok();
        assert_eq!(counted["statuses"][0]["orders"], n, "{counted}");
    }
    let session = "SELECT count(*) FROM pg_stat_activity WHERE usename = 'roka_app'";
    let sessions: i64 = on_copy.query_one(session, &[]).await.unwrap().get(0);
    assert!(sessions > 0, "the reports did not read the copy");
    on_copy
        .execute("SELECT pg_wal_replay_pause()", &[])
        .await
        .unwrap();
    bob.post("/api/orders", order).await.ok();
    let counted = manager.get("/api/orders/by-status").await.ok();
    on_copy
        .execute("SELECT pg_wal_replay_resume()", &[])
        .await
        .unwrap();
    assert_eq!(counted["statuses"][0]["orders"], 21, "{counted}");
}

/// Longer than this nobody waits for what he sent: a program that hangs on a connection to a machine that is gone fails here.
const SOON: Duration = Duration::from_secs(30);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a database and a copy of it: ROKA_TEST_BOTH, ROKA_TEST_COPY, ROKA_TEST_ENDS"]
async fn orders_go_on_when_the_copy_takes_the_place_of_the_database() {
    let needed = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let (both, copy, ends) = (
        needed("ROKA_TEST_BOTH"),
        needed("ROKA_TEST_COPY"),
        needed("ROKA_TEST_ENDS"),
    );
    let first = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let manager = first.sign_up("manager@example.com").await;
    let store = manager
        .post("/api/stores", json!({"name": "Corner"}))
        .await
        .ok();
    let store = store["id"].as_str().unwrap().to_owned();
    let tea = json!({"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}, "stock": 1_000_000, "published": true});
    let product = manager
        .post(&format!("/api/stores/{store}/products"), tea)
        .await
        .ok();
    let product = product["id"].as_str().unwrap().to_owned();
    first.sign_up("bob@example.com").await;

    reports_are_never_old(&first, &copy, &store, &product).await;

    // The address names both, and asks for the one that can be written.
    let url = format!(
        "postgres://roka_app:dev@{both}/{}?target_session_attrs=read-write",
        first.database()
    );
    let settings = [
        ("APP_DATABASE_URL", url.as_str()),
        ("APP_RATE", "100000"),
        ("APP_BURST", "100000"),
    ];
    let app = first.again(shop::app(), &settings).await;
    let bob = app.anyone().signed_in("bob@example.com", PASSWORD).await;
    let order = json!({"store_id": store, "lines": [{"product_id": product, "quantity": 1}], "address": "1 High Street", "phone": "+44 20 7946 0000"});

    let (over, placed, not_ready) = (
        AtomicBool::new(false),
        AtomicUsize::new(0),
        AtomicBool::new(false),
    );
    let orders = |who: usize| {
        let (bob, order, over, placed) = (&bob, &order, &over, &placed);
        async move {
            let mut n = 0;
            while !over.load(Ordering::Acquire) {
                n += 1;
                // The same key until it is answered: as a page or a program does that was not told how it went.
                let (key, begun) = (format!("order-{who}-{n}"), Instant::now());
                loop {
                    let answer = bob.post_with_key("/api/orders", order.clone(), &key).await;
                    if answer.status < 300 {
                        break;
                    }
                    assert_eq!(answer.status, 503, "it passes: {}", answer.body);
                    assert!(begun.elapsed() < SOON, "not answered in {SOON:?}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                placed.fetch_add(1, Ordering::AcqRel);
            }
        }
    };
    let asked = async {
        while !over.load(Ordering::Acquire) {
            if app.anyone().get("/readyz").await.status == 503 {
                not_ready.store(true, Ordering::Release);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let switched = async {
        while placed.load(Ordering::Acquire) < 40 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let ended = tokio::task::spawn_blocking(move || {
            std::process::Command::new("sh")
                .args(["-c", &ends])
                .status()
        });
        assert!(ended.await.unwrap().unwrap().success());
        let begun = Instant::now();
        roka_database::single(&copy)
            .await
            .unwrap()
            .execute("SELECT pg_promote()", &[])
            .await
            .unwrap();
        let before = placed.load(Ordering::Acquire);
        while placed.load(Ordering::Acquire) < before + 40
            || app.anyone().get("/readyz").await.status != 200
        {
            assert!(begun.elapsed() < SOON, "it does not go on");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let took = begun.elapsed().as_secs_f64();
        println!("goes on {took:.1} s after the copy was promoted");
        over.store(true, Ordering::Release);
    };
    tokio::join!(orders(0), orders(1), orders(2), orders(3), asked, switched);

    let said = not_ready.load(Ordering::Acquire);
    assert!(said, "it never said it was not ready");
    let (server, _) = copy.rsplit_once('/').unwrap();
    let now = format!("{server}/{}", first.database());
    let now = roka_database::single(&now).await.unwrap();
    let there = now.query_one("SELECT count(*) FROM shop.orders", &[]).await;
    let there: i64 = there.unwrap().get(0);
    let placed = placed.load(Ordering::Acquire);
    assert_eq!(usize::try_from(there).unwrap(), placed + 21);
}
