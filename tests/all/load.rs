//! How many orders a second the shop takes, and how many lists it gives, over real HTTP on this machine. Run by hand, built for
//! release, alone on the machine: `cargo nextest run --release -p roka-tests --run-ignored only --no-capture -E "test(load::)"`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a measurement says what it measured"
)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use roka_testing::{TestApp, Value, json};

/// Requests under way at once: about as many as there are connections to the database, and a few more.
const AT_ONCE: usize = 16;
const FOR: Duration = Duration::from_secs(20);

struct Measured {
    done: usize,
    failed: usize,
    took: Vec<Duration>,
    over: Duration,
}

impl Measured {
    fn say(&mut self, what: &str) {
        self.took.sort_unstable();
        let at =
            |p: f64| self.took[((self.took.len() - 1) as f64 * p) as usize].as_secs_f64() * 1000.0;
        println!(
            "{what}: {} done, {} failed, {:.0} a second; ms p50 {:.2} p90 {:.2} p99 {:.2} max {:.2}",
            self.done,
            self.failed,
            self.done as f64 / self.over.as_secs_f64(),
            at(0.5),
            at(0.9),
            at(0.99),
            at(1.0)
        );
    }
}

/// So many at once for so long, each again as soon as it is answered.
async fn closed_loop<F, Fut>(each: Vec<F>) -> Measured
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send,
{
    let begun = Instant::now();
    let workers = each.into_iter().map(|send| {
        tokio::spawn(async move {
            let (mut took, mut failed, mut n) = (Vec::new(), 0, 0);
            while begun.elapsed() < FOR {
                let at = Instant::now();
                if send(n).await {
                    took.push(at.elapsed());
                } else {
                    failed += 1;
                }
                n += 1;
            }
            (took, failed)
        })
    });
    let mut all = Measured {
        done: 0,
        failed: 0,
        took: Vec::new(),
        over: Duration::ZERO,
    };
    for worker in workers.collect::<Vec<_>>() {
        let (took, failed) = worker.await.unwrap();
        all.done += took.len();
        all.failed += failed;
        all.took.extend(took);
    }
    all.over = begun.elapsed();
    all
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, run by hand"]
async fn orders_and_lists() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_DB_MAX_CONNS", "16"),
        ("APP_RATE", "100000"),
        ("APP_BURST", "100000"),
    ];
    let app = TestApp::start(shop::app(), &settings).await;
    let manager = app.sign_up("manager@example.com").await;
    let store = manager
        .post("/api/stores", json!({"name": "Corner"}))
        .await
        .ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let product = json!({"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}, "stock": 1_000_000, "published": true});
    let product = manager
        .post(&format!("/api/stores/{store}/products"), product)
        .await
        .ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut cookies = Vec::new();
    for n in 0..AT_ONCE {
        let customer = app.sign_up(&format!("customer{n}@example.com")).await;
        cookies.push(customer.cookie().unwrap());
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let (_stop, stops) = tokio::sync::watch::channel(false);
    tokio::spawn(roka::web::serve(
        listener,
        app.router(),
        stops,
        Duration::from_secs(1),
        roka::web::Comes::default(),
    ));
    let http = reqwest::Client::builder()
        .pool_max_idle_per_host(AT_ONCE)
        .build()
        .unwrap();
    let order = Arc::new(
        json!({"store_id": store, "lines": [{"product_id": product, "quantity": 1}], "address": "1 High Street"}),
    );
    let placing: Vec<_> = cookies
        .iter()
        .enumerate()
        .map(|(worker, cookie)| {
            let (http, at, cookie, order) =
                (http.clone(), at.clone(), cookie.clone(), order.clone());
            move |n: usize| {
                let request = http
                    .post(format!("{at}/api/orders"))
                    .header("cookie", cookie.clone())
                    .header("idempotency-key", format!("load-{worker}-{n}"))
                    .json(&*order);
                async move { request.send().await.is_ok_and(|r| r.status() == 201) }
            }
        })
        .collect();
    let power = std::process::Command::new("powerprofilesctl")
        .arg("get")
        .output();
    let power = power
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    println!(
        "power: {power}; {AT_ONCE} at once for {FOR:?}; server, database and the one who asks on this machine"
    );
    closed_loop(placing).await.say("place an order");
    let orders: Vec<i64> = app.sql("SELECT count(*) FROM shop.orders", &[]).await;
    println!("orders now: {}", orders[0]);
    let listing: Vec<_> = cookies
        .iter()
        .map(|cookie| {
            let (http, at, cookie) = (http.clone(), at.clone(), cookie.clone());
            move |_: usize| {
                let request = http
                    .get(format!("{at}/api/orders?page_size=50"))
                    .header("cookie", cookie.clone());
                async move {
                    let Ok(answer) = request.send().await else {
                        return false;
                    };
                    answer.status() == 200
                        && answer.json::<Value>().await.is_ok_and(|page| {
                            page["data"].as_array().is_some_and(|d| d.len() == 50)
                        })
                }
            }
        })
        .collect();
    closed_loop(listing)
        .await
        .say("a customer's orders, a page of 50");
}
