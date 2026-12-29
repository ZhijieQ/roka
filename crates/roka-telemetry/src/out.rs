use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

use anyhow::Context as _;
use bytes::Bytes;
use opentelemetry::Context;
use opentelemetry_proto::{
    tonic::collector::{
        metrics::v1::{ExportMetricsServiceRequest, ExportMetricsServiceResponse},
        trace::v1::ExportTraceServiceResponse,
    },
    tonic::resource::v1 as proto,
    transform::common::tonic::ResourceAttributesWithSchema,
};
use opentelemetry_sdk::{
    Resource,
    error::{OTelSdkError, OTelSdkResult},
    metrics::{Temporality, data::ResourceMetrics, exporter::PushMetricExporter},
};
use prost::Message;
use reqwest::{
    Client, StatusCode, Url,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER},
    redirect::Policy,
};
use tokio::{
    runtime::{Builder, Handle},
    sync::{Notify, oneshot, watch},
};

const TOGETHER: usize = 512;
const LARGEST: usize = 512 << 10;
const WAIT: usize = 8 << 20;
const EVERY: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(10);
const REST: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(30);
const LONGEST_ASKED: Duration = Duration::from_mins(5);
const LARGEST_ANSWER: usize = 64 << 10;
const SAID_AGAIN: Duration = Duration::from_mins(1);

use crate::wire::{Around, Finished};

pub struct To<'a> {
    pub at: &'a str,
    pub headers: &'a [(String, String)],
    pub service: &'static str,
    pub version: &'static str,
    pub machine: &'a str,
    pub environment: &'static str,
}

#[derive(Clone)]
struct Post {
    client: Client,
    to: Url,
}

enum No {
    Again(String, Option<Duration>),
    Never(String),
}

impl Post {
    async fn send(&self, body: Bytes) -> Result<Vec<u8>, No> {
        let asked = self.client.post(self.to.clone()).body(body);
        let mut came = asked.send().await.map_err(|e| No::Again(why(e), None))?;
        let (status, wait) = (came.status(), came.headers().get(RETRY_AFTER));
        let wait = wait.and_then(|said| said.to_str().ok()?.trim().parse().ok());
        let wait = wait.map(|seconds| Duration::from_secs(seconds).min(LONGEST_ASKED));
        let mut answer = Vec::new();
        while let Some(more) = came.chunk().await.map_err(|e| No::Again(why(e), None))? {
            if answer.len() + more.len() > LARGEST_ANSWER {
                break;
            }
            answer.extend_from_slice(&more);
        }
        match status {
            _ if status.is_success() => Ok(answer),
            StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT => Err(No::Again(status.to_string(), wait)),
            _ => Err(No::Never(status.to_string())),
        }
    }
}

fn why(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut said = error.to_string();
    let mut from = std::error::Error::source(&error);
    while let Some(error) = from {
        let more = error.to_string();
        if !said.contains(&more) {
            said = format!("{said}: {more}");
        }
        from = error.source();
    }
    said
}

struct Told {
    what: &'static str,
    away: Option<Instant>,
    lost: u64,
    said: Option<Instant>,
}

impl Told {
    fn new(what: &'static str) -> Self {
        Self {
            what,
            away: None,
            lost: 0,
            said: None,
        }
    }

    fn not_taken(&mut self, why: &str) {
        if self.away.is_none() {
            self.away = Some(Instant::now());
            tracing::warn!(what = self.what, why, "the collector does not take it");
        }
    }

    fn taken(&mut self) {
        let lost = self.lost;
        if let Some(since) = self.away.take() {
            let seconds = since.elapsed().as_secs();
            tracing::warn!(
                what = self.what,
                seconds,
                lost,
                "the collector takes it again"
            );
        } else if lost > 0 && self.said.is_none_or(|said| said.elapsed() > SAID_AGAIN) {
            self.said = Some(Instant::now());
            tracing::warn!(what = self.what, lost, "more came than the collector took");
        } else {
            return;
        }
        self.lost = 0;
    }

    fn at_the_end(&self) {
        if self.lost > 0 {
            tracing::warn!(what = self.what, lost = self.lost, "not all of it was sent");
        }
    }
}

#[derive(Default)]
struct Batch {
    body: Vec<u8>,
    spans: usize,
}

struct Waits {
    full: VecDeque<Batch>,
    now: Batch,
    held: usize,
    lost: u64,
}

pub(crate) struct Queue {
    around: Around,
    waits: Mutex<Waits>,
    enough: Notify,
}

impl Queue {
    fn new(whose: &Resource) -> Self {
        let whose = ResourceAttributesWithSchema::from(whose);
        let whose = proto::Resource {
            attributes: whose.attributes.0,
            ..proto::Resource::default()
        };
        let waits = Waits {
            full: VecDeque::new(),
            now: Batch::default(),
            held: 0,
            lost: 0,
        };
        Self {
            around: Around::new(&whose.encode_to_vec(), "app"),
            waits: Mutex::new(waits),
            enough: Notify::new(),
        }
    }

    pub fn add(&self, span: &Finished<'_>) {
        let size = span.size();
        let mut waits = self.waits();
        if waits.held + size > WAIT {
            waits.lost += 1;
            return;
        }
        let is_full = waits.now.body.len() + size > LARGEST && waits.now.spans > 0;
        if is_full {
            let full = waits.new_batch();
            waits.full.push_back(full);
        }
        let now = &mut waits.now;
        let before = now.body.len();
        if now.spans == 0 {
            now.body.extend_from_slice(self.around.begins());
        }
        span.write(size, &mut now.body);
        now.spans += 1;
        let enough = is_full || now.spans == TOGETHER;
        let more = now.body.len() - before;
        waits.held += more;
        drop(waits);
        if enough {
            self.enough.notify_one();
        }
    }

    fn many(&self) -> usize {
        let waits = self.waits();
        waits.full.len() + usize::from(waits.now.spans > 0)
    }

    fn next(&self) -> Option<Batch> {
        let mut waits = self.waits();
        let next = match waits.full.pop_front() {
            Some(full) => full,
            None if waits.now.spans > 0 => waits.new_batch(),
            None => return None,
        };
        waits.held -= next.body.len();
        drop(waits);
        Some(next)
    }

    fn waits(&self) -> MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lost(&self) -> u64 {
        std::mem::take(&mut self.waits().lost)
    }
}

impl Waits {
    fn new_batch(&mut self) -> Batch {
        let new = Batch {
            body: Vec::with_capacity(self.now.body.len()),
            spans: 0,
        };
        std::mem::replace(&mut self.now, new)
    }
}

struct Sends {
    queue: Arc<Queue>,
    post: Post,
    told: Told,
    stops: watch::Receiver<bool>,
}

impl Sends {
    async fn goes_on(mut self) {
        let mut last = false;
        while !last {
            last = *self.stops.borrow_and_update();
            if !last {
                tokio::select! {
                    () = self.queue.enough.notified() => {}
                    () = tokio::time::sleep(EVERY) => {}
                    _ = self.stops.changed() => {}
                }
            }
            for _ in 0..self.queue.many() {
                let Some(batch) = self.queue.next() else {
                    break;
                };
                self.deliver(batch).await;
            }
        }
        self.told.lost += self.queue.lost();
        self.told.at_the_end();
    }

    async fn deliver(&mut self, mut batch: Batch) {
        let many = batch.spans as u64;
        self.queue.around.closes(&mut batch.body);
        let body = Bytes::from(batch.body);
        let mut rest = REST;
        loop {
            let last = *self.stops.borrow_and_update();
            let wait = match self.post.send(body.clone()).await {
                Ok(answer) => {
                    let answer = ExportTraceServiceResponse::decode(&*answer).unwrap_or_default();
                    if let Some(some) = answer.partial_success
                        && some.rejected_spans > 0
                    {
                        self.told.lost += some.rejected_spans.unsigned_abs();
                        self.told.not_taken(&some.error_message);
                    } else {
                        self.told.lost += self.queue.lost();
                        self.told.taken();
                    }
                    return;
                }
                Err(No::Again(why, wait)) => {
                    self.told.not_taken(&why);
                    wait
                }
                Err(No::Never(why)) => {
                    self.told.not_taken(&why);
                    self.told.lost += many;
                    return;
                }
            };
            if last {
                self.told.lost += many;
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(wait.unwrap_or(rest)) => {}
                _ = self.stops.changed() => {}
            }
            rest = (rest * 2).min(LONGEST_REST);
        }
    }
}

pub(crate) struct Spans {
    pub queue: Arc<Queue>,
    stops: watch::Sender<bool>,
    over: Mutex<Receiver<()>>,
}

impl Spans {
    pub fn stop(&self, within: Duration) -> bool {
        self.stops.send_replace(true);
        let over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        over.recv_timeout(within).is_ok()
    }
}

pub(crate) struct Metrics {
    post: Post,
    sends: Handle,
    told: Mutex<Told>,
}

impl PushMetricExporter for Metrics {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        let body = ExportMetricsServiceRequest::from(metrics).encode_to_vec();
        let post = self.post.clone();
        let sent = self
            .sends
            .spawn(async move { post.send(body.into()).await })
            .await;
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let why = match sent {
            Ok(Ok(answer)) => {
                let answer = ExportMetricsServiceResponse::decode(&*answer).unwrap_or_default();
                let some = answer.partial_success;
                match some.filter(|some| some.rejected_data_points > 0) {
                    Some(some) => some.error_message,
                    None => {
                        told.taken();
                        return Ok(());
                    }
                }
            }
            Ok(Err(No::Again(why, _) | No::Never(why))) => why,
            Err(ended) => ended.to_string(),
        };
        told.not_taken(&why);
        Err(OTelSdkError::InternalFailure(why))
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }

    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        Ok(())
    }

    fn temporality(&self) -> Temporality {
        Temporality::Cumulative
    }
}

pub(crate) struct Out {
    pub spans: Spans,
    pub metrics: Metrics,
    pub thread: Thread,
}

pub(crate) struct Thread {
    _goes_on: oneshot::Sender<()>,
}

impl Out {
    pub fn to(to: &To<'_>, whose: &Resource) -> anyhow::Result<Self> {
        let mut headers = HeaderMap::new();
        for (name, value) in to.headers {
            let mut value = HeaderValue::from_str(value).context("a header for the collector")?;
            value.set_sensitive(true);
            headers.insert(HeaderName::try_from(name)?, value);
        }
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-protobuf"),
        );
        let client = Client::builder()
            .default_headers(headers)
            .user_agent(concat!("roka/", env!("CARGO_PKG_VERSION")))
            .redirect(Policy::none())
            .timeout(ANSWER)
            .build()?;
        let at = to.at.trim_end_matches('/');
        let post = |path: &str| {
            Ok::<_, anyhow::Error>(Post {
                client: client.clone(),
                to: format!("{at}{path}").parse()?,
            })
        };
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let queue = Arc::new(Queue::new(whose));
        let (stops, heard) = watch::channel(false);
        let (says, over): (SyncSender<()>, _) = sync_channel(1);
        let (goes_on, gone) = oneshot::channel();
        let metrics = Metrics {
            post: post("/v1/metrics")?,
            sends: runtime.handle().clone(),
            told: Mutex::new(Told::new("metrics")),
        };
        let sends = Sends {
            queue: queue.clone(),
            post: post("/v1/traces")?,
            told: Told::new("traces"),
            stops: heard,
        };
        std::thread::Builder::new()
            .name("telemetry".to_owned())
            .spawn(move || {
                let _apart = Context::enter_telemetry_suppressed_scope();
                runtime.block_on(async {
                    sends.goes_on().await;
                    let _ = says.send(());
                    let _ = gone.await;
                });
            })?;
        Ok(Self {
            spans: Spans {
                queue,
                stops,
                over: Mutex::new(over),
            },
            metrics,
            thread: Thread { _goes_on: goes_on },
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use axum::{Router, http::StatusCode, routing::post};
    use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
    use tokio::sync::mpsc;
    use tracing::subscriber::with_default;
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    type Answer = (StatusCode, [(&'static str, &'static str); 1]);
    const WELL: Answer = (StatusCode::OK, [("x", "")]);
    const BUSY: Answer = (StatusCode::SERVICE_UNAVAILABLE, [("retry-after", "0")]);

    struct Collector {
        at: String,
        came: mpsc::UnboundedReceiver<Vec<String>>,
        answers: mpsc::UnboundedSender<Answer>,
    }

    impl Collector {
        async fn new() -> Self {
            let (says, came) = mpsc::unbounded_channel();
            let (answers, next) = mpsc::unbounded_channel::<Answer>();
            let next = Arc::new(tokio::sync::Mutex::new(next));
            let takes = move |body: Bytes| {
                let (says, next) = (says.clone(), next.clone());
                async move {
                    let asked = ExportTraceServiceRequest::decode(body).unwrap();
                    let spans = asked.resource_spans.into_iter().flat_map(|r| r.scope_spans);
                    let names = spans.flat_map(|s| s.spans).map(|span| span.name);
                    let _ = says.send(names.collect());
                    match next.lock().await.recv().await {
                        Some(answer) => answer,
                        None => std::future::pending().await,
                    }
                }
            };
            let all = Router::new().route("/v1/traces", post(takes));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, all).await.unwrap() });
            Self { at, came, answers }
        }

        async fn came(&mut self) -> Vec<String> {
            let came = tokio::time::timeout(Duration::from_secs(20), self.came.recv());
            came.await.unwrap().unwrap()
        }
    }

    fn sends_to(at: &str) -> (Spans, Thread) {
        let to = To {
            at,
            headers: &[],
            service: "tried",
            version: "1",
            machine: "one",
            environment: "development",
        };
        let out = Out::to(&to, &Resource::builder_empty().build()).unwrap();
        (out.spans, out.thread)
    }

    fn said(by: &Spans, names: &[&str]) {
        only_said(by, names);
        by.queue.enough.notify_one();
    }

    fn only_said(by: &Spans, names: &[&str]) {
        let to = Some(by.queue.clone());
        let all = tracing_subscriber::registry().with(crate::spans::Spans { to });
        with_default(all, || {
            for name in names {
                tracing::info_span!("tried", otel.name = name);
            }
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_busy_collector_did_not_take_is_sent_again_and_what_it_refuses_is_not() {
        let mut collector = Collector::new().await;
        let (spans, _thread) = sends_to(&collector.at);
        let refused = (StatusCode::BAD_REQUEST, [("x", "")]);
        for answer in [BUSY, BUSY, WELL, refused, WELL] {
            collector.answers.send(answer).unwrap();
        }
        said(&spans, &["one"]);
        for _ in 0..3 {
            assert_eq!(collector.came().await, ["one"]);
        }
        said(&spans, &["two"]);
        assert_eq!(collector.came().await, ["two"]);
        said(&spans, &["three"]);
        assert_eq!(collector.came().await, ["three"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_collector_that_does_not_answer_holds_nothing_up_and_no_more_is_kept_than_may_wait() {
        let mut collector = Collector::new().await;
        let (spans, _thread) = sends_to(&collector.at);
        said(&spans, &["first"]);
        assert_eq!(collector.came().await, ["first"]);
        let begun = Instant::now();
        let long = "more".repeat(1000);
        let many = WAIT / long.len();
        said(&spans, &vec![&*long; many + 100]);
        assert!(begun.elapsed() < Duration::from_secs(1));
        {
            let waits = spans.queue.waits();
            assert!(waits.held <= WAIT && waits.held > WAIT - 2 * long.len());
            assert!((100..200).contains(&waits.lost), "{}", waits.lost);
        }
        let begun = Instant::now();
        assert!(!spans.stop(Duration::from_millis(200)));
        assert!(begun.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn few_that_are_long_do_not_wait_for_more_to_come() {
        let mut collector = Collector::new().await;
        let (spans, _thread) = sends_to(&collector.at);
        collector.answers.send(WELL).unwrap();
        let long = "long".repeat(1000);
        let begun = Instant::now();
        only_said(&spans, &vec![&*long; LARGEST / long.len() + 1]);
        assert!(!collector.came().await.is_empty());
        assert!(begun.elapsed() < EVERY / 2, "{:?}", begun.elapsed());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_last_are_sent_before_the_end() {
        let mut collector = Collector::new().await;
        let (spans, _thread) = sends_to(&collector.at);
        collector.answers.send(WELL).unwrap();
        said(&spans, &["last"]);
        assert!(spans.stop(Duration::from_secs(5)));
        assert_eq!(collector.came().await, ["last"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nobody_waits_at_the_end_for_a_collector_that_is_not_there() {
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", nobody.local_addr().unwrap());
        drop(nobody);
        let (spans, _thread) = sends_to(&at);
        said(&spans, &["one", "two"]);
        let begun = Instant::now();
        assert!(spans.stop(Duration::from_secs(5)));
        assert!(begun.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn what_is_written_is_what_a_collector_reads() {
        use opentelemetry_proto::tonic::{
            common::v1::{AnyValue, ArrayValue, any_value::Value},
            trace::v1::{Span, Status},
        };
        use tracing::field::Empty;

        let whose = Resource::builder_empty().with_service_name("shop");
        let queue = Arc::new(Queue::new(&whose.build()));
        let to = Some(queue.clone());
        let all = tracing_subscriber::registry().with(crate::spans::Spans { to });
        let long = "\u{e9}".repeat(40_000);
        let outside = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
        let headers = [("traceparent", outside), ("tracestate", "a=b")];
        let headers: std::collections::HashMap<_, _> = headers
            .map(|(name, said)| (name.to_owned(), said.to_owned()))
            .into();
        with_default(all, || {
            let wrong = anyhow::anyhow!("deep").context("near");
            let error: &(dyn std::error::Error + 'static) = wrong.as_ref();
            let one = tracing::info_span!(
                "one",
                otel.name = "GET /a",
                otel.kind = "server",
                text = long,
                shown = %"plain",
                yes = true,
                below = -5,
                most = u64::MAX,
                part = 0.25,
                error,
                none = Empty,
                later = Empty,
                otel.status_code = Empty
            );
            one.record("later", 200_u16);
            one.record("otel.status_code", "ERROR");
            crate::link(&one, &headers);
            one.in_scope(|| {
                let call = crate::Call::begins().unwrap();
                call.over(
                    Duration::from_millis(3),
                    ["SELECT", "", "shop"],
                    &[("sql", "$1")],
                    true,
                );
                let two = tracing::info_span!("two");
                let here = crate::Place::here().unwrap();
                let three = tracing::info_span!(parent: None, "three");
                here.goes_on_in(&three);
                two.follows_from(&three);
            });
            assert!(crate::Call::begins().is_none());
            for (name, code, said) in [("four", "OK", None), ("five", "error", Some("why"))] {
                let one = tracing::info_span!(
                    "one",
                    otel.name = name,
                    otel.status_code = code,
                    otel.status_description = said
                );
                one.record("otel.status_code", code);
            }
        });
        let mut batch = queue.next().unwrap();
        assert_eq!((batch.spans, queue.waits().held), (6, 0));
        queue.around.closes(&mut batch.body);
        let asked = ExportTraceServiceRequest::decode(&*batch.body).unwrap();
        let mut of = asked.resource_spans.into_iter().next().unwrap();
        let service = of.resource.unwrap().attributes.remove(0);
        assert_eq!(service.key, "service.name");
        let scope = of.scope_spans.remove(0);
        assert_eq!(scope.scope.unwrap().name, "app");
        let named = |name: &str| -> Span {
            let mut found = scope.spans.iter().filter(|span| span.name == name);
            found.next().unwrap().clone()
        };
        let one = named("GET /a");
        let said: Vec<_> = one
            .attributes
            .iter()
            .map(|one| (&*one.key, one.value.clone().unwrap().value.unwrap()))
            .collect();
        let text = |said: &str| Value::StringValue(said.to_owned());
        let values = vec![AnyValue {
            value: Some(text("deep")),
        }];
        let deep = ArrayValue { values };
        let expected = [
            ("text", text(&long)),
            ("shown", text("plain")),
            ("yes", Value::BoolValue(true)),
            ("below", Value::IntValue(-5)),
            ("most", text(&u64::MAX.to_string())),
            ("part", Value::DoubleValue(0.25)),
            ("error", text("near")),
            ("error.chain", Value::ArrayValue(deep)),
            ("later", Value::IntValue(200)),
        ];
        assert_eq!(said, expected);
        assert_eq!((one.kind, one.flags), (2, 0x101));
        assert!(one.parent_span_id.is_empty());
        assert!(one.start_time_unix_nano > 0);
        assert!(one.end_time_unix_nano >= one.start_time_unix_nano);
        let wrong = Status {
            code: 2,
            message: String::new(),
        };
        assert_eq!(one.status, Some(wrong.clone()));
        let link = &one.links[0];
        assert_eq!(link.trace_state, "a=b");
        assert_eq!(
            (link.trace_id[0], link.span_id[7], link.flags),
            (0x01, 0xef, 0x301)
        );

        let call = named("SELECT shop");
        assert_eq!(call.parent_span_id, one.span_id);
        assert_eq!(call.trace_id, one.trace_id);
        assert_eq!((call.kind, call.status), (3, Some(wrong)));
        let took = call.end_time_unix_nano - call.start_time_unix_nano;
        assert_eq!(took, 3_000_000);
        let (two, three) = (named("two"), named("three"));
        assert_eq!((two.kind, &two.parent_span_id), (1, &one.span_id));
        assert_eq!((&three.parent_span_id, three.flags), (&one.span_id, 0x301));
        assert_eq!(two.links[0].span_id, three.span_id);
        assert_eq!(named("four").status.unwrap().code, 1);
        let five = named("five").status.unwrap();
        assert_eq!((five.code, &*five.message), (2, "why"));
    }
}
