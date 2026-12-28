//! The same page of orders in JSON and in gRPC: how long each takes, and what it costs. Run by hand, built for release, alone on the
//! machine: `cargo nextest run --release -p roka-tests --test grpc --run-ignored only --no-capture -E "test(swift::)"`.
#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a measurement says what it measured"
)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use roka_testing::TestApp;

use prost::Message;

use crate::{
    key,
    open_shop::{open_store, order},
    served, with,
};

/// Under way at once: about as many as there are connections to the database.
const AT_ONCE: usize = 16;
const ROUND: Duration = Duration::from_secs(5);

fn power() -> String {
    let said = std::process::Command::new("powerprofilesctl")
        .arg("get")
        .output();
    said.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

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
            while begun.elapsed() < ROUND {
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

/// What this program used of the processors, those who ask in it as well, in milliseconds.
fn used() -> f64 {
    let threads = std::fs::read_dir("/proc/self/task").unwrap();
    let each = threads.filter_map(|one| {
        let at = one.ok()?.path().join("schedstat");
        let said = std::fs::read_to_string(at).ok()?;
        said.split(' ').next()?.parse::<f64>().ok()
    });
    each.sum::<f64>() / 1e6
}

/// The same page of orders by HTTP/1.1 in JSON and by gRPC, each read into its types, in turns: how far apart two rounds of the same
/// are says what a difference is worth.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, run by hand"]
async fn json_and_grpc() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_DB_MAX_CONNS", "16"),
        ("APP_RATE", "100000"),
        ("APP_BURST", "100000"),
    ];
    let app = TestApp::start(shop::app(), &settings).await;
    let (_, store, product) = open_store(&app, "manager@example.com", 1000).await;
    let (ann, _) = key(&app, "ann").await;
    let who = app.anyone().with_key(&ann);
    for _ in 0..50 {
        let placed = who.post("/api/orders", order(&store, &product, 1)).await;
        placed.ok();
    }
    let on = Arc::new(served(&app).await);
    let http = reqwest::Client::builder()
        .pool_max_idle_per_host(AT_ONCE)
        .build()
        .unwrap();
    println!(
        "power: {}; {AT_ONCE} at once for {ROUND:?} a round; all on this machine",
        power()
    );
    for limit in [1_u8, 50] {
        for round in 1..=3 {
            let by_json = (0..AT_ONCE).map(|_| {
                let (http, ann) = (http.clone(), ann.clone());
                let at = format!("{}/api/orders?limit={limit}", on.at);
                move |_: usize| {
                    let asked = http.get(&at).bearer_auth(&ann);
                    async move {
                        let answer = match asked.send().await {
                            Ok(answer) => answer,
                            Err(no) => {
                                println!("no answer: {no:?}");
                                return false;
                            }
                        };
                        let read = answer.json::<Listed>().await;
                        read.is_ok_and(|all| all.data.len() == usize::from(limit))
                    }
                }
            });
            let by_grpc = (0..AT_ONCE).map(|_| {
                let (on, bearer) = (on.clone(), format!("Bearer {ann}"));
                move |_: usize| {
                    let asked = AskedInGrpc {
                        limit: Some(limit.into()),
                    };
                    let asked = with(asked.encode_to_vec(), &[("authorization", &bearer)]);
                    let on = on.clone();
                    async move {
                        let answer = on.sends("/shop.OrdersService/ListOrder", asked).await;
                        let read = answer.map(|all| ListedInGrpc::decode(all.get_ref().as_slice()));
                        matches!(read, Ok(Ok(all)) if all.data.len() == usize::from(limit))
                    }
                }
            });
            let before = used();
            let mut json = closed_loop(by_json.collect()).await;
            let between = used();
            let mut grpc = closed_loop(by_grpc.collect()).await;
            let after = used();
            for (what, all, ms) in [
                ("JSON", &mut json, between - before),
                ("gRPC", &mut grpc, after - between),
            ] {
                all.say(&format!("{limit} orders, round {round}, {what}"));
                println!(
                    "    {:.3} ms of the processors for each",
                    ms / all.done as f64
                );
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Listed {
    data: Vec<Listing>,
}
#[derive(serde::Deserialize)]
#[expect(dead_code, reason = "it is read as whoever uses it reads it")]
struct Listing {
    id: String,
    customer_id: String,
    store_id: String,
    status: String,
    total: Total,
    placed_at: String,
    paid_at: Option<String>,
    address: String,
    phone: Option<String>,
}
#[derive(serde::Deserialize)]
#[expect(dead_code, reason = "it is read as whoever uses it reads it")]
struct Total {
    amount: i64,
    currency: String,
}

#[derive(Clone, PartialEq, Message)]
struct AskedInGrpc {
    #[prost(int64, optional, tag = "4")]
    limit: Option<i64>,
}
#[derive(Clone, PartialEq, Message)]
struct ListedInGrpc {
    #[prost(message, repeated, tag = "1")]
    data: Vec<ListingInGrpc>,
}
#[derive(Clone, PartialEq, Message)]
struct ListingInGrpc {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    customer_id: String,
    #[prost(string, tag = "3")]
    store_id: String,
    #[prost(string, tag = "4")]
    status: String,
    #[prost(message, optional, tag = "5")]
    total: Option<TotalInGrpc>,
    #[prost(string, tag = "6")]
    placed_at: String,
    #[prost(string, optional, tag = "7")]
    paid_at: Option<String>,
    #[prost(string, tag = "8")]
    address: String,
    #[prost(string, optional, tag = "9")]
    phone: Option<String>,
}
#[derive(Clone, PartialEq, Message)]
struct TotalInGrpc {
    #[prost(int64, tag = "1")]
    amount: i64,
    #[prost(string, tag = "2")]
    currency: String,
}
