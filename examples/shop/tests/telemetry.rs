#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{Router, body::Bytes, extract::State, http::HeaderMap, routing::post};
use opentelemetry_proto::tonic::{
    collector::{metrics::v1::ExportMetricsServiceRequest, trace::v1::ExportTraceServiceRequest},
    common::v1::{AnyValue, KeyValue, any_value::Value as Said},
    metrics::v1::{Metric, metric::Data},
    trace::v1::{Span, span::SpanKind, status::StatusCode},
};
use prost::Message;
use roka::prelude::Value;
use roka_testing::{TestApp, json};
use uuid::Uuid;

const SECRETS: [&str; 5] = [
    "A tea nobody knows",
    "1 Hidden Street",
    "+44 20 7946 0123",
    "key-of-this-try",
    "only-the-collector",
];
const STRANGER: &str = "0123456789abcdef0123456789abcdef";

#[derive(Default)]
struct Got {
    spans: Vec<Span>,
    metrics: BTreeMap<String, Metric>,
    whose: BTreeSet<BTreeMap<String, String>>,
    raw: Vec<u8>,
    headers: Vec<HeaderMap>,
}

type Kept = Arc<Mutex<Got>>;

fn said(value: Option<AnyValue>) -> String {
    match value.and_then(|value| value.value) {
        Some(Said::StringValue(said)) => said,
        Some(Said::IntValue(n)) => n.to_string(),
        Some(Said::BoolValue(is)) => is.to_string(),
        other => format!("{other:?}"),
    }
}

fn all(of: &[KeyValue]) -> BTreeMap<String, String> {
    let each = of.iter().cloned();
    each.map(|one| (one.key, said(one.value))).collect()
}

async fn takes_spans(State(kept): State<Kept>, headers: HeaderMap, body: Bytes) {
    let asked = ExportTraceServiceRequest::decode(body.clone()).unwrap();
    let mut kept = kept.lock().unwrap();
    kept.raw.extend_from_slice(&body);
    kept.headers.push(headers);
    for of in asked.resource_spans {
        kept.whose.insert(all(&of.resource.unwrap().attributes));
        let spans = of.scope_spans.into_iter().flat_map(|scope| scope.spans);
        kept.spans.extend(spans);
    }
}

async fn takes_metrics(State(kept): State<Kept>, headers: HeaderMap, body: Bytes) {
    let asked = ExportMetricsServiceRequest::decode(body.clone()).unwrap();
    let mut kept = kept.lock().unwrap();
    kept.raw.extend_from_slice(&body);
    kept.headers.push(headers);
    for of in asked.resource_metrics {
        kept.whose.insert(all(&of.resource.unwrap().attributes));
        let metrics = of.scope_metrics.into_iter().flat_map(|scope| scope.metrics);
        for metric in metrics {
            kept.metrics.insert(metric.name.clone(), metric);
        }
    }
}

async fn collector(at: &str) -> (String, Kept) {
    let kept = Kept::default();
    let all = Router::new()
        .route("/v1/traces", post(takes_spans))
        .route("/v1/metrics", post(takes_metrics))
        .with_state(kept.clone());
    let listener = tokio::net::TcpListener::bind(at).await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, all).await.unwrap() });
    (at, kept)
}

struct Serving {
    shop: Child,
    at: String,
    http: reqwest::Client,
    cookie: String,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.shop.kill();
    }
}

impl Serving {
    async fn of(app: &TestApp, collector: &str) -> Self {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listens = free.local_addr().unwrap().to_string();
        drop(free);
        let mut shop = Command::new(std::env::var_os("CARGO_BIN_EXE_shop").unwrap());
        let shop = shop
            .arg("serve")
            .env_remove("APP_TEST_DATABASE_URL")
            .env_remove("APP_TEST_OTLP")
            .env_remove("APP_TEST_OTLP_BACK")
            .env_remove("RUST_LOG")
            .envs(app.settings().iter().cloned())
            .envs([
                ("APP_LISTEN", listens.as_str()),
                ("APP_DRAIN", "0s"),
                ("APP_MACHINE", "till-1"),
                ("APP_OTLP_ENDPOINT", collector),
                (
                    "APP_OTLP_HEADERS",
                    "Authorization=Bearer%20only-the-collector",
                ),
                ("OTEL_TRACES_SAMPLER", "always_off"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "key=nobody-may-read"),
                ("OTEL_BSP_MAX_QUEUE_SIZE", ""),
                (
                    "OTEL_RESOURCE_ATTRIBUTES",
                    "host.name=till-1,service.name=another",
                ),
                ("OTEL_METRIC_EXPORT_INTERVAL", "60000"),
            ])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let this = Self {
            shop,
            at: format!("http://{listens}"),
            http: reqwest::Client::new(),
            cookie: app.admin().await.cookie().unwrap(),
        };
        let begun = Instant::now();
        loop {
            let ready = this.http.get(format!("{}/readyz", this.at)).send().await;
            if ready.is_ok_and(|answer| answer.status() == 200) {
                return this;
            }
            assert!(
                begun.elapsed() < Duration::from_secs(20),
                "it does not serve"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn post(&self, path: &str) -> u16 {
        let asked = self.http.post(format!("{}{path}", self.at));
        let asked = asked
            .header("cookie", &self.cookie)
            .header("content-type", "application/json")
            .header(
                "idempotency-key",
                format!("key-of-this-try-{}", Uuid::new_v4().simple()),
            )
            .header("traceparent", format!("00-{STRANGER}-0123456789abcdef-01"))
            .body("{}");
        asked.send().await.unwrap().status().as_u16()
    }

    fn stop(mut self) -> (Vec<Value>, Duration) {
        let begun = Instant::now();
        let stops = Command::new("kill")
            .arg(self.shop.id().to_string())
            .status();
        assert!(stops.unwrap().success());
        let mut log = String::new();
        let mut from = self.shop.stderr.take().unwrap();
        std::io::Read::read_to_string(&mut from, &mut log).unwrap();
        assert!(self.shop.wait().unwrap().success(), "{log}");
        (
            log.lines().map(|line| line.parse().unwrap()).collect(),
            begun.elapsed(),
        )
    }
}

async fn an_order(app: &TestApp) -> String {
    let admin = app.admin().await;
    let store = admin.post("/api/stores", json!({"name": "Corner"})).await;
    let store = store.ok()["id"].as_str().unwrap().to_owned();
    let tea = json!({"name": SECRETS[0], "price": {"amount": 1250, "currency": "EUR"}, "stock": 9, "published": true});
    let products = format!("/api/stores/{store}/products");
    let tea = admin.post(&products, tea);
    let tea = tea.await.ok()["id"].clone();
    let order = json!({"store_id": store, "lines": [{"product_id": tea, "quantity": 1}], "address": SECRETS[1], "phone": SECRETS[2]});
    let order = admin.post("/api/orders", order).await.ok();
    order["order"]["id"].as_str().unwrap().to_owned()
}

fn told_of<'a>(log: &'a [Value], what: &'a str, says: &'a str) -> impl Iterator<Item = &'a Value> {
    log.iter()
        .filter(move |line| line["what"] == what && line["msg"] == says)
}

async fn receipts(app: &TestApp) -> i64 {
    let sql = "SELECT count(*) FROM roka.audit WHERE action = 'orders.send_receipt'";
    app.sql(sql, &[]).await[0]
}

async fn audited(app: &TestApp, trace: Uuid) -> Vec<String> {
    let sql = "SELECT DISTINCT action FROM roka.audit WHERE trace = $1 ORDER BY action";
    app.sql(sql, &[&trace]).await
}

async fn pays_and_looks(app: &TestApp, to: &str, kept: &Kept) -> Vec<HeaderMap> {
    let order = an_order(app).await;
    let shop = Serving::of(app, to).await;
    let payment = format!("/api/orders/{order}/payment");
    assert_eq!(shop.post(&payment).await, 200);
    assert_eq!(shop.post(&payment).await, 422, "it is paid");
    assert_eq!(shop.post("/api/nothing").await, 404);
    let begun = Instant::now();
    while receipts(app).await == 0 {
        assert!(begun.elapsed() < Duration::from_secs(20), "no receipt");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let cookie = shop.cookie.clone();
    let (log, took) = tokio::task::block_in_place(|| shop.stop());
    assert!(took < Duration::from_secs(5), "{took:?}: {log:#?}");
    let mut unheeded = log
        .iter()
        .filter(|line| line["level"] == "WARN" && line["names"].is_string());
    let one = unheeded
        .next()
        .expect("nobody is told that a setting does nothing");
    assert_eq!(
        one["names"],
        "OTEL_EXPORTER_OTLP_HEADERS, OTEL_TRACES_SAMPLER"
    );
    assert!(unheeded.next().is_none(), "{log:#?}");
    assert!(!format!("{log:?}").contains("nobody-may-read"));

    let got = std::mem::take(&mut *kept.lock().unwrap());
    let named = |name: &'static str| got.spans.iter().filter(move |span| span.name == name);
    let paid = named("POST /api/orders/{id}/payment")
        .find(|span| all(&span.attributes)["http.response.status_code"] == "200")
        .expect("no span of the request");
    let of = all(&paid.attributes);
    assert_eq!(paid.kind(), SpanKind::Server);
    assert_eq!(of["http.request.method"], "POST");
    assert_eq!(of["http.route"], "/api/orders/{id}/payment");
    assert_eq!(of["url.path"], payment);
    assert!(
        paid.parent_span_id.is_empty(),
        "a stranger's trace is not gone on with"
    );
    let link = Uuid::from_slice(&paid.links[0].trace_id).unwrap();
    assert_eq!(link.simple().to_string(), STRANGER);
    assert_eq!(named("POST").count(), 1, "what is not there has no route");

    let task = named("task orders.send_receipt").next().unwrap();
    assert_eq!(task.kind(), SpanKind::Consumer);
    assert_eq!(task.trace_id, paid.trace_id);
    assert_eq!(task.parent_span_id, paid.span_id);
    assert_eq!(all(&task.attributes)["app.task.outcome"], "done");
    for (whose, statement) in [
        (paid, "UPDATE shop.orders"),
        (paid, "INSERT roka_tasks.task"),
        (task, "SELECT shop.orders"),
        (task, "INSERT roka.audit"),
    ] {
        let found = named(statement).find(|span| span.parent_span_id == whose.span_id);
        let found = found.unwrap_or_else(|| {
            let mine = got
                .spans
                .iter()
                .filter(|s| s.parent_span_id == whose.span_id);
            let names: Vec<_> = mine.map(|span| &span.name).collect();
            panic!("{} has no {statement}: {names:?}", whose.name)
        });
        let of = all(&found.attributes);
        assert_eq!(found.kind(), SpanKind::Client);
        assert_eq!(found.trace_id, paid.trace_id);
        assert_eq!(of["db.system.name"], "postgresql");
        assert!(of["db.query.text"].contains('$'), "{of:?}");
    }
    let trace = Uuid::from_slice(&paid.trace_id).unwrap();
    let audited = audited(app, trace).await;
    let actions = ["notices.out", "orders.order.payment", "orders.send_receipt"];
    assert_eq!(audited, actions);
    let lines = log
        .iter()
        .filter(|line| line["trace_id"] == trace.simple().to_string());
    let lines: BTreeSet<_> = lines.filter_map(|line| line["msg"].as_str()).collect();
    assert!(
        lines.is_superset(&BTreeSet::from(["request", "task"])),
        "{lines:?}"
    );

    assert_eq!(got.whose.len(), 1, "{:?}", got.whose);
    let whose = got.whose.first().unwrap();
    assert_eq!(whose["service.name"], "shop");
    assert_eq!(whose["host.name"], "till-1");
    assert_eq!(whose["service.version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(whose["deployment.environment.name"], "development");
    assert!(
        whose["service.instance.id"].starts_with("till-1-"),
        "{whose:?}"
    );

    for (name, unit) in [
        ("http.server.request.duration", "s"),
        ("db.client.operation.duration", "s"),
        ("app.tasks.duration", "s"),
        ("app.rounds.duration", "s"),
        ("db.client.connection.count", "{connection}"),
        ("db.client.connection.max", "{connection}"),
        ("db.client.connection.pending_requests", "{request}"),
        ("app.tasks.due", "{task}"),
    ] {
        let metric = got.metrics.get(name);
        let metric = metric.unwrap_or_else(|| panic!("no {name}: {:?}", got.metrics.keys()));
        assert_eq!(metric.unit, unit, "{name}");
        match metric.data.as_ref().unwrap() {
            Data::Histogram(of) => {
                assert_eq!(unit, "s", "{name}");
                assert_eq!(of.aggregation_temporality, 2, "{name}");
                for point in &of.data_points {
                    assert_eq!(point.bucket_counts.iter().sum::<u64>(), point.count);
                    assert_eq!(point.explicit_bounds[..2], [0.0005, 0.001], "{name}");
                    assert_eq!(point.bucket_counts.len(), point.explicit_bounds.len() + 1);
                }
            }
            Data::Sum(of) => {
                assert_eq!(
                    unit,
                    if name.ends_with("requests") {
                        "{request}"
                    } else {
                        "{connection}"
                    }
                );
                assert!(!of.is_monotonic, "{name}");
            }
            Data::Gauge(_) => assert_eq!(unit, "{task}", "{name}"),
            other @ (Data::ExponentialHistogram(_) | Data::Summary(_)) => {
                panic!("{name}: {other:?}")
            }
        }
    }
    let Some(Data::Histogram(requests)) = &got.metrics["http.server.request.duration"].data else {
        panic!("no histogram");
    };
    let paid = requests
        .data_points
        .iter()
        .map(|point| (all(&point.attributes), point.count));
    let paid: Vec<_> = paid
        .filter(|(of, _)| {
            of.get("http.route")
                .is_some_and(|route| route.ends_with("/payment"))
        })
        .map(|(of, count)| (of["http.response.status_code"].clone(), count))
        .collect();
    let paid = BTreeMap::from_iter(paid);
    assert_eq!(
        paid,
        BTreeMap::from([("200".to_owned(), 1), ("422".to_owned(), 1)])
    );

    for span in got.spans.iter().filter(|span| span.name != "GET /readyz") {
        assert!(
            span.events.is_empty(),
            "what the log says is sent too: {:?}",
            span.events
        );
        assert_ne!(
            span.status.as_ref().unwrap().code(),
            StatusCode::Error,
            "{span:?}"
        );
    }
    let session = cookie.split_once('=').unwrap().1;
    for secret in SECRETS.into_iter().chain([session]) {
        let has = got
            .raw
            .windows(secret.len())
            .any(|some| some == secret.as_bytes());
        assert!(!has, "{secret} is sent");
    }
    got.headers
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_its_statements_and_its_task_are_one_trace() {
    let app = TestApp::start(shop::app(), &[]).await;
    let (to, kept) = collector("127.0.0.1:0").await;
    for headers in pays_and_looks(&app, &to, &kept).await {
        assert_eq!(headers["authorization"], "Bearer only-the-collector");
        assert_eq!(headers["content-type"], "application/x-protobuf");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_collector_that_is_not_there_is_told_once_and_stops_nothing() {
    let app = TestApp::start(shop::app(), &[]).await;
    let order = an_order(&app).await;
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let to = format!("http://{}", nobody.local_addr().unwrap());
    drop(nobody);
    let shop = Serving::of(&app, &to).await;
    assert_eq!(
        shop.post(&format!("/api/orders/{order}/payment")).await,
        200
    );
    let (log, took) = tokio::task::block_in_place(|| shop.stop());
    assert!(took < Duration::from_secs(5), "{took:?}: {log:#?}");
    for what in ["traces", "metrics"] {
        let mut told = told_of(&log, what, "the collector does not take it");
        let told = (told.next(), told.next());
        assert!(matches!(told, (Some(_), None)), "{what}: {log:?}");
        let why = told.0.unwrap()["why"].as_str().unwrap();
        assert!(why.contains("refused"), "{why}");
    }
    let lost = told_of(&log, "traces", "not all of it was sent")
        .next()
        .unwrap();
    assert!(lost["lost"].as_u64() > Some(0), "{lost}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs an OpenTelemetry Collector"]
async fn a_real_collector_takes_it_and_passes_it_on() {
    let name =
        |name| std::env::var(name).expect("where the collector is, and where it passes it on to");
    let app = TestApp::start(shop::app(), &[]).await;
    let (_, kept) = collector(&name("APP_TEST_OTLP_BACK")).await;
    pays_and_looks(&app, &name("APP_TEST_OTLP"), &kept).await;
}
